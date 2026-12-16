"""runtime-upgrade and runtime-revert: another Incus version under the existing workspaces (owner builds).

A real sandbox: signed bundles on the flash, real verification, activation, rollback, records and database copies. No
daemon runs; what a newer Incus would do to its database is written by the test itself.
"""

from __future__ import annotations

import fcntl
import json
import os
import shutil
import subprocess
import unittest

from unraid.tests.ctl_support import CTL, Sandbox

OLD, NEW = "7.5.1", "7.7"
UNSQUASHFS = b"#!/bin/sh\necho 'unsquashfs version 4.6'\nexit 1\n"
RECORDS = {"play": ("incus", "persist.json", "persistent"), "workloads": ("workloads", "workloads.json", "workloads")}


class Upgrade(unittest.TestCase):
    def setUp(self):
        self.sb = Sandbox()
        self.addCleanup(self.sb.cleanup)
        self.pool = self.sb.root / "mnt/cache/polyseat"
        self.pool.mkdir()
        self.pool.chmod(0o755)
        (self.sb.root / "proc/self").mkdir(parents=True)
        (self.sb.root / "proc/self/mountinfo").write_text("")
        self.old = self.put_bundle(OLD)
        for ws in RECORDS:
            self.workspace(ws)
        res = self.run_ctl(f'cmd_activate {self.old["sha"]}')
        self.assertEqual(res.returncode, 0, res.stderr)
        self.new = self.put_bundle(NEW)

    def put_bundle(self, version, **kwargs):
        b = self.sb.make_bundle(version, extra={"tools/unsquashfs": UNSQUASHFS}, executable=("tools/unsquashfs",), **kwargs)
        self.sb.bundles.mkdir(parents=True, exist_ok=True)
        for key, suffix in (("archive", "tar.gz"), ("manifest", "manifest.json"), ("sig", "manifest.json.sig")):
            shutil.copy(b[key], self.sb.bundles / f"{b['sha']}.{suffix}")
        return b

    def workspace(self, ws, version=OLD, instances=("box",)):
        folder, record, kind = RECORDS[ws]
        data = self.pool / folder
        for path in (data, data / "incus", data / "incus/database", data / "incus/database/global"):
            path.mkdir()
        data.chmod(0o711)
        (data / "incus/database/local.db").write_bytes(b"local " + ws.encode())
        (data / "incus/database/global/db.bin").write_bytes(b"global of " + version.encode())
        for name in instances:
            (data / "incus/storage-pools" / ws / "containers" / name).mkdir(parents=True)
        (data / record).write_text(json.dumps({"schema": 1, "kind": kind, "incus_version": version, "created_at": 7}))
        self.clean_stop(ws, instances)
        return data

    def clean_stop(self, ws, instances=("box",)):
        f = self.data(ws) / "clean-stop.json"
        f.write_text(json.dumps({"schema": 1, "archive_sha256": "a" * 64, "stopped_at": 1,
                                 "instances": [{"name": n, "status": "Stopped", "autostart": "" if ws == "play" else "true"} for n in instances]}))
        f.chmod(0o600)

    def data(self, ws):
        return self.pool / RECORDS[ws][0]

    def record(self, ws):
        return json.loads((self.data(ws) / RECORDS[ws][1]).read_text())

    def versions(self):
        return {ws: self.record(ws)["incus_version"] for ws in RECORDS}

    def db(self, ws):
        return (self.data(ws) / "incus/database/global/db.bin").read_bytes()

    def migrate(self, ws):
        """What the new version does on its first start: the clean stop is used up and the database is its own."""
        (self.data(ws) / "clean-stop.json").rename(self.data(ws) / "clean-stop.used.json")
        (self.data(ws) / "incus/database/global/db.bin").write_bytes(b"global of " + NEW.encode())
        (self.data(ws) / "incus/database/global/patches").write_bytes(b"new")

    def run_ctl(self, body, approved=1, pre=""):
        script = r"""
          POLYSEAT_ROOT="$1"; POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner
          init_paths; SCHEMA="$2"; APPROVED=""" + str(approved) + r"""
          WL_CGROUP_ROOT=$1/cg WL_CGROUP=$1/cg/polyseat-unraid-workloads CANARY_CGROUP=$1/cg/polyseat-unraid-canary
          CANARY_WATCHDOG_CGROUP=$1/cg/polyseat-unraid-canary-watchdog WL_PROC=$1/proc CANARY_PROC=$1/proc
          mkdir -p "$RUN_DIR" "$LOG_DIR"; LOG_ENABLED=1
          me=$(id -u) mg=$(id -g)
          stat() { local out; out=$(command stat "$@") || return; out=${out//$me $mg/0 0}; printf '%s\n' "${out//$me /0 }"; }
          canary_host_sha256() { printf '%064d\n' 0; }
          PERSIST_MIN_FREE_KB=1  # /tmp, where the sandbox is, can be a small tmpfs
          """ + pre + "\n" + body
        return subprocess.run(["bash", "-c", "source <(sed '$d' \"$1\")\nshift\n" + script, "upgrade", str(CTL), str(self.sb.root),
                               str(CTL.parent.parent / "schema.json")],
                              env={"PATH": os.environ["PATH"]}, capture_output=True, text=True, timeout=120)

    def upgrade(self, **kwargs):
        return self.run_ctl("cmd_runtime_upgrade", **kwargs)

    def revert(self, **kwargs):
        return self.run_ctl("cmd_runtime_revert", **kwargs)

    def backups(self, ws):
        return sorted(p.name for p in self.data(ws).iterdir() if p.name.startswith("before-incus-"))

    def assert_untouched(self, res, needle):
        self.assertNotEqual(res.returncode, 0, res.stdout + res.stderr)
        self.assertIn(needle, res.stderr)
        self.assertEqual(self.sb.pointer()["current"], self.old["sha"])
        self.assertEqual(self.sb.current_link(), f"slots/{self.old['sha']}")
        for ws in RECORDS:
            if (self.data(ws) / RECORDS[ws][1]).exists():
                self.assertNotIn("upgraded_from", self.record(ws))


class UpgradeTests(Upgrade):
    def test_runtime_and_both_workspaces_move_together_and_the_old_state_is_kept(self):
        res = self.upgrade()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn(f"runtime upgraded to Incus {NEW}", res.stdout)
        self.assertEqual((self.sb.pointer()["current"], self.sb.pointer()["previous"]), (self.new["sha"], self.old["sha"]))
        self.assertEqual(self.sb.current_link(), f"slots/{self.new['sha']}")
        for ws, (_, record, kind) in RECORDS.items():
            with self.subTest(ws):
                rec = self.record(ws)
                self.assertEqual((rec["kind"], rec["incus_version"], rec["upgraded_from"], rec["created_at"]), (kind, NEW, OLD, 7))
                self.assertEqual(self.backups(ws), [rec["upgrade_backup"]])
                kept = self.data(ws) / rec["upgrade_backup"]
                self.assertEqual(oct(kept.stat().st_mode & 0o777), "0o700")
                self.assertEqual(json.loads((kept / record).read_text())["incus_version"], OLD)
                self.assertEqual((kept / "database/global/db.bin").read_bytes(), b"global of 7.5.1")
                self.assertEqual((kept / "contents").read_text(), f"{ws}/containers/box\n")
                self.assertEqual(self.db(ws), b"global of 7.5.1", "the database itself is left to Incus")
                self.assertTrue((self.data(ws) / "clean-stop.json").exists(), "the next start still needs and finds it")
        self.assertFalse((self.sb.state / "journal.json").exists())

    def test_the_next_start_of_either_kind_accepts_the_upgraded_workspace(self):
        check = r'''
          read_pointer
          (wl_enter; wl_record_check) && echo wl-ok
          (workspace_enter play; persist_state_prepare "$PTR_CURRENT") && echo play-ok'''
        self.assertIn("wl-ok", self.run_ctl(check).stdout)
        self.clean_stop("play")
        self.assertEqual(self.upgrade().returncode, 0)
        res = self.run_ctl(check)
        self.assertIn("wl-ok", res.stdout, res.stderr)
        self.assertIn("play-ok", res.stdout, res.stderr)

    def test_a_second_run_changes_nothing(self):
        self.assertEqual(self.upgrade().returncode, 0)
        before = self.sb.tree_fingerprint(self.pool)
        res = self.upgrade()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("nothing to do", self.sb.log_file.read_text())
        self.assertEqual(self.sb.tree_fingerprint(self.pool), before)

    def test_a_run_that_died_after_the_activation_is_finished_by_the_next(self):
        res = self.upgrade(pre="workspace_adopt() { return 1; }")
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("run runtime-upgrade again", res.stderr)
        self.assertEqual((self.sb.pointer()["current"], self.versions()), (self.new["sha"], {"play": OLD, "workloads": OLD}))
        res = self.upgrade()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(self.versions(), {"play": NEW, "workloads": NEW})

    def test_a_missing_workspace_is_no_obstacle(self):
        shutil.rmtree(self.data("play"))
        self.assertEqual(self.upgrade().returncode, 0)
        self.assertEqual(self.record("workloads")["incus_version"], NEW)
        self.assertFalse(self.data("play").exists())

    def test_the_admins_word_is_needed_and_only_owner_builds_have_the_command(self):
        self.assert_untouched(self.upgrade(approved=0), "--approve required")
        self.assert_untouched(self.upgrade(pre="POLYSEAT_APPROVAL_MODE=signed"), "owner-mode build")
        self.assert_untouched(self.run_ctl("cmd_runtime_upgrade extra"), "usage: runtime-upgrade")
        for gate, mode in (("closed", "owner"), ("canary", "signed")):
            res = self.run_ctl(f"POLYSEAT_RELEASE_GATE={gate} POLYSEAT_APPROVAL_MODE={mode}; require_mutation_allowed runtime-upgrade; echo passed")
            self.assertNotIn("passed", res.stdout)

    def test_the_command_line_reaches_them_through_the_gate_and_the_lock(self):
        main = CTL.read_text()[CTL.read_text().index("\nmain() {"):]
        gate, lock = main.index("  require_mutation_allowed"), main.index("  acquire_lock")
        for verb in ("runtime-upgrade", "runtime-revert"):
            with self.subTest(verb):
                self.assertIn(verb + " | ", main[:gate])
                self.assertIn(f"    {verb}) cmd_{verb.replace('-', '_')} ", main[lock:])
                res = self.sb.ctl(verb, "--approve")  # the committed source is no owner build
                self.assertNotEqual(res.code, 0)
                self.assertIn(f"{verb} needs an owner-mode build", res.err)
        self.assertIn("runtime-upgrade | runtime-revert) play_lock_free ||", main[gate:lock])
        self.assertEqual(self.sb.pointer()["current"], self.old["sha"])

    def test_nothing_is_changed_while_anything_runs(self):
        cases = {
            "Incus is running": "svc_pid() { echo 1; }",
            "cgroup still exists": 'mkdir -p "$CANARY_CGROUP"',
            "workloads processes are still there": 'mkdir -p "$WL_CGROUP"',
            "needs a recovery first": 'echo "{}" > "$RUN_DIR/play-host.json"',
        }
        for needle, pre in cases.items():
            with self.subTest(needle):
                self.assert_untouched(self.upgrade(pre=pre), needle)
                shutil.rmtree(self.sb.root / "cg", ignore_errors=True)
                (self.sb.run_dir / "play-host.json").unlink(missing_ok=True)
                self.assertEqual(self.backups("workloads"), [])
        proc = self.sb.root / "proc/4711"
        proc.mkdir()
        (proc / "cgroup").write_text("0::/elsewhere\n")
        (proc / "cmdline").write_text("incusd\0")
        (proc / "environ").write_bytes(f"INCUS_DIR={self.data('workloads')}/incus\0".encode())
        self.assert_untouched(self.upgrade(), "still works on")

    def test_a_workloads_daemon_that_starts_or_stops_holds_the_upgrade_off(self):
        self.sb.run_dir.mkdir(parents=True, exist_ok=True)
        lock = self.run_ctl('printf "%s" "$WL_LOCKFILE"').stdout
        with open(lock, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            self.assert_untouched(self.upgrade(), "in transition")

    def test_the_lock_is_held_until_the_records_are_written(self):
        probe = r'''
          eval "$(declare -f workspace_adopt | sed '1s/workspace_adopt/real_adopt/')"
          workspace_adopt() { flock -n "$WL_LOCKFILE" true && echo "UNLOCKED" >&2; real_adopt "$@"; }'''
        res = self.upgrade(pre=probe)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertNotIn("UNLOCKED", res.stderr)

    def test_a_workspace_without_a_clean_stop_is_refused(self):
        for ws in RECORDS:
            with self.subTest(ws):
                stop = self.data(ws) / "clean-stop.json"
                stop.rename(self.data(ws) / "away")
                self.assertNotEqual(self.upgrade().returncode, 0)
                self.assertEqual(self.versions(), {"play": OLD, "workloads": OLD})
                self.assertEqual(self.backups("play") + self.backups("workloads"), [])
                (self.data(ws) / "away").rename(stop)
        self.assertEqual(self.sb.pointer()["current"], self.old["sha"])

    def test_a_full_dataset_is_no_place_for_a_backup(self):
        self.assert_untouched(self.upgrade(pre="PERSIST_MIN_FREE_KB=$((1 << 50))"), "cannot be taken to Incus")

    def test_only_reviewed_version_pairs_are_taken(self):
        self.put_bundle("7.8.0")
        self.assert_untouched(self.upgrade(), "Incus 7.5.1 to 7.8.0 is not a reviewed upgrade")

    def test_a_foreign_unreadable_or_linked_workspace_is_refused(self):
        record = self.data("workloads") / "workloads.json"
        good = record.read_text()
        for bad in ("{", '{"schema": 1, "kind": "persistent", "incus_version": "7.5.1"}', '{"schema": 1, "kind": "workloads"}'):
            record.write_text(bad)
            res = self.upgrade()
            self.assertIn("missing or unreadable", res.stderr)
            self.assertEqual(self.sb.pointer()["current"], self.old["sha"])
        record.write_text(good)
        database = self.data("workloads") / "incus/database"
        database.rename(self.data("workloads") / "elsewhere")
        database.symlink_to(self.data("workloads") / "elsewhere")
        self.assert_untouched(self.upgrade(), "database is missing")

    def test_a_tampered_bundle_or_a_bad_copy_changes_nothing(self):
        self.assert_untouched(self.upgrade(pre="sync() { :; }\ncp() { command cp \"$@\"; [[ ${*: -1} != */database ]] || echo x >> \"${*: -1}/local.db\"; }"),
                              "cannot back up")
        (self.sb.bundles / f"{self.new['sha']}.tar.gz").write_bytes(b"tampered")
        self.assert_untouched(self.upgrade(), "failed verification")

    def test_binaries_that_do_not_run_here_leave_the_old_version_in_place(self):
        for f in self.sb.bundles.glob(f"{self.new['sha']}.*"):
            f.unlink()
        self.put_bundle(NEW, fail_smoke=True)
        res = self.upgrade()
        self.assertNotEqual(res.returncode, 0)
        self.assertEqual(self.sb.pointer()["current"], self.old["sha"])
        self.assertEqual(self.versions(), {"play": OLD, "workloads": OLD})


class RevertTests(Upgrade):
    def setUp(self):
        super().setUp()
        self.assertEqual(self.upgrade().returncode, 0)

    def test_the_old_runtime_gets_its_own_databases_records_and_clean_stops_back(self):
        for ws in RECORDS:
            self.migrate(ws)
        res = self.revert()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn(f"runtime back on Incus {OLD}", res.stdout)
        self.assertEqual(self.sb.pointer()["current"], self.old["sha"])
        self.assertEqual(self.versions(), {"play": OLD, "workloads": OLD})
        for ws in RECORDS:
            with self.subTest(ws):
                self.assertNotIn("upgraded_from", self.record(ws))
                self.assertEqual(self.db(ws), b"global of 7.5.1")
                self.assertFalse((self.data(ws) / "incus/database/global/patches").exists())
                kept = [p for p in self.data(ws).iterdir() if p.name.startswith("reverted-database.")]
                self.assertEqual([(p / "global/db.bin").read_bytes() for p in kept], [b"global of 7.7"])
                self.assertEqual([p.name for p in self.data(ws).iterdir() if "restore" in p.name], [])
        # The old version opens it again, also when the new one never came up, and a play session uses it too.
        res = self.run_ctl('read_pointer; (wl_enter; wl_record_check) && echo wl-ok; (workspace_enter play; persist_state_prepare "$PTR_CURRENT") && echo play-ok; owner_bundle_select')
        self.assertEqual(res.stdout.split(), ["wl-ok", "play-ok", self.old["sha"]], res.stderr)

    def test_up_again_after_a_revert(self):
        self.assertEqual(self.revert().returncode, 0)
        self.put_bundle(NEW)
        self.assertEqual(self.upgrade().returncode, 0)
        self.assertEqual(self.versions(), {"play": NEW, "workloads": NEW})

    def test_a_second_revert_does_not_go_anywhere_else(self):
        self.assertEqual(self.revert().returncode, 0)
        before = self.sb.tree_fingerprint(self.pool)
        res = self.revert()
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("no previous runtime bundle", res.stderr)
        self.assertEqual(self.sb.tree_fingerprint(self.pool), before)

    def refused(self, res, needle):
        self.assertNotEqual(res.returncode, 0, res.stdout)
        self.assertIn(needle, res.stderr)
        self.assertEqual(self.sb.pointer()["current"], self.new["sha"])
        self.assertEqual(self.versions(), {"play": NEW, "workloads": NEW})

    def test_instances_made_or_removed_since_make_the_old_database_wrong(self):
        pool = self.data("workloads") / "incus/storage-pools/workloads/containers"
        (pool / "another").mkdir()
        self.refused(self.revert(), "added or removed since the upgrade")
        (pool / "another").rmdir()
        (pool / "box").rename(pool / "renamed")
        self.refused(self.revert(), "added or removed since the upgrade")
        (pool / "renamed").rename(pool / "box")
        self.assertEqual(self.revert().returncode, 0)

    def test_it_needs_the_word_a_quiet_host_and_a_complete_backup(self):
        self.refused(self.revert(approved=0), "--approve required")
        self.refused(self.revert(pre='mkdir -p "$WL_CGROUP"'), "workloads processes are still there")
        shutil.rmtree(self.sb.root / "cg")
        kept = self.data("play") / self.backups("play")[0]
        for part in ("database", "clean-stop.json", "persist.json", "contents"):
            with self.subTest(part):
                (kept / part).rename(self.data("play") / "away")
                self.refused(self.revert(), "is incomplete")
                (self.data("play") / "away").rename(kept / part)
        rec = self.record("play")
        for name in ("../../elsewhere", "before-incus-7.7.1/../x", ""):
            (self.data("play") / "persist.json").write_text(json.dumps({**rec, "upgrade_backup": name}))
            self.refused(self.revert(), "names no backup")

    def test_a_revert_that_died_half_way_is_finished_by_the_next(self):
        for ws in RECORDS:
            self.migrate(ws)
        res = self.revert(pre='write_json_atomic() { return 1; }')
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("run runtime-revert again", res.stderr)
        res = self.revert()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual((self.versions(), self.db("play"), self.db("workloads")),
                         ({"play": OLD, "workloads": OLD}, b"global of 7.5.1", b"global of 7.5.1"))


if __name__ == "__main__":
    unittest.main()
