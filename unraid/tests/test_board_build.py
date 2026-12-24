"""How the phone board gets into a package: build-board.sh, board-licenses.py, and POLYSEAT_BOARD of build-plugin-package.sh.

No Rust is compiled here. The build script runs in a small tree of its own with stand-ins for cargo, rustc and readelf; the
real build is the last step of the CI job "phone-board".
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ROOT / "scripts"
CTL = ROOT / "plugin/src/emhttp/scripts/polyseatctl"
TARGET = "x86_64-unknown-linux-musl"
OUTPUT = ["SHA256SUMS", "polyseat-board", "polyseat-board.licenses.txt", "polyseat-board.version"]
MIT = "Permission is hereby granted, free of charge, to any person\nobtaining a copy: {}\n"


def tree(root: Path) -> dict:
    """Every file below root with its content and mode."""
    return {str(p.relative_to(root)): (p.read_bytes(), stat.S_IMODE(p.stat().st_mode)) for p in sorted(root.rglob("*")) if p.is_file()}


class Temp(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="polyseat-board-build-")
        self.addCleanup(temp.cleanup)
        self.tmp = Path(temp.name)


class Workspace:
    """What `cargo metadata` says about a small workspace, with the crates' directories."""

    def __init__(self, root: Path):
        self.root = root
        self.packages, self.nodes, self.members = [], {}, []
        self.sysroot = root / "sysroot"
        docs = self.sysroot / "share/doc/rust/licenses"
        docs.mkdir(parents=True)
        (docs / "Apache-2.0.txt").write_text("Apache License\nVersion 2.0\nTERMS\n")
        (docs / "LLVM-exception.txt").write_text("---- LLVM Exceptions ----\n")
        self.own = root / "LICENSE"
        self.own.write_text("GNU GENERAL PUBLIC LICENSE\nVersion 3\n")
        (root / "board").mkdir()

    def crate(self, name, terms="MIT", texts=None, deps=(), own=False, macro=False, version="1.0.0"):
        directory = self.root / ("board/crates" if own else "registry") / f"{name}-{version}"
        directory.mkdir(parents=True)
        for file, text in (texts or {}).items():
            (directory / file).write_text(text)
        (directory / "src").mkdir()
        self.packages.append({"id": name, "name": name, "version": version, "license": terms, "source": None if own else "registry+x",
                              "manifest_path": str(directory / "Cargo.toml"), "targets": [{"kind": ["proc-macro" if macro else "lib"]}]})
        self.nodes[name] = [{"pkg": d, "dep_kinds": [{"kind": k} for k in kinds]} for d, kinds in deps]
        if own:
            self.members.append(name)
        return directory

    def metadata(self) -> dict:
        return {"packages": self.packages, "workspace_members": self.members, "workspace_root": str(self.root / "board"),
                "resolve": {"nodes": [{"id": i, "deps": d} for i, d in self.nodes.items()]}}


class LicenceTests(Temp):
    def setUp(self):
        super().setUp()
        self.ws = Workspace(self.tmp)
        link = [None]
        self.ws.crate("polyseat-board", "GPL-3.0-or-later", own=True, version="0.3.0", deps=[
            ("own-part", link), ("alpha", link), ("beta", link), ("picture", link), ("derive", link), ("compiler", ["build"]),
            ("tester", ["dev"]), ("both", ["build", None])])
        self.ws.crate("own-part", "GPL-3.0-or-later", own=True)
        self.ws.crate("alpha", "MIT", {"LICENSE-MIT": MIT.format("alpha's authors"), "lib.rs": "not a licence"}, deps=[("deep", link)])
        # the same words with other line breaks, as crates have them
        self.ws.crate("beta", "MIT", {"LICENSE.md": "\n  " + MIT.format("alpha's authors").replace("\n", " ") + "\n\n"})
        self.ws.crate("deep", "Zlib", {"COPYING": "zlib terms of deep"})
        self.ws.crate("picture", "MIT AND IJG", {"LICENCE.txt": "terms of picture"})
        self.ws.crate("derive", "MIT", {"LICENSE": "terms of derive"}, macro=True, deps=[("parser", link)])
        self.ws.crate("parser", "MIT", {"LICENSE": "terms of parser"})
        self.ws.crate("compiler", "MIT", {"LICENSE": "terms of compiler"})
        self.ws.crate("tester", "MIT", {"LICENSE": "terms of tester"})
        self.ws.crate("both", "MIT", {"UNLICENSE": "terms of both"})
        self.out = self.tmp / "licenses.txt"

    def collect(self, metadata=None):
        path = self.tmp / "metadata.json"
        path.write_text(json.dumps(metadata or self.ws.metadata()))
        return subprocess.run([sys.executable, str(SCRIPTS / "board-licenses.py"), str(path), str(self.ws.sysroot), str(self.ws.own), str(self.out)],
                              capture_output=True, text=True, check=False)

    def refused(self, *needles):
        res = self.collect()
        self.assertEqual(res.returncode, 2, res.stderr)
        self.assertEqual(res.stderr.count("\n"), 1, "one sentence, no traceback")
        for needle in needles:
            self.assertIn(needle, res.stderr)
        self.assertFalse(self.out.exists())

    def test_everything_that_is_linked_is_named_and_nothing_else(self):
        self.assertEqual(self.collect().returncode, 0)
        text = self.out.read_text()
        parts = re.findall(r"^  (\S.*?)  +(\S.*)$", text.split("=" * 100)[0], re.MULTILINE)
        self.assertEqual(parts, [("alpha 1.0.0", "MIT"), ("beta 1.0.0", "MIT"), ("both 1.0.0", "MIT"), ("deep 1.0.0", "Zlib"),
                                 ("own-part 1.0.0", "GPL-3.0-or-later"), ("picture 1.0.0", "MIT AND IJG"),
                                 ("polyseat-board 0.3.0", "GPL-3.0-or-later"), ("Rust's standard library", "MIT OR Apache-2.0"),
                                 ("LLVM's compiler-rt and libunwind (with Rust)", "Apache-2.0 WITH LLVM-exception"), ("musl", "MIT")])
        # what only runs while building, or only in tests, is not in the program
        for name in ("derive", "parser", "compiler", "tester"):
            self.assertNotIn(name + " 1.0.0", text)
            self.assertNotIn(f"terms of {name}", text)
        self.assertTrue(text.startswith("polyseat-board 0.3.0 is free software under the GPL-3.0-or-later."))

    def test_each_text_is_there_once_with_the_parts_it_belongs_to(self):
        self.assertEqual(self.collect().returncode, 0)
        text = self.out.read_text()
        sections = re.findall(r"^={100}\n(.*?)\n={100}\n\n(.*?)\n(?=\n={100}|\Z)", text, re.MULTILINE | re.DOTALL)
        found = {names: body.strip("\n").split("\n")[0] for names, body in sections}
        self.assertEqual(found, {
            "alpha 1.0.0, beta 1.0.0": "Permission is hereby granted, free of charge, to any person",
            "both 1.0.0": "terms of both", "deep 1.0.0": "zlib terms of deep", "own-part 1.0.0, polyseat-board 0.3.0": "GNU GENERAL PUBLIC LICENSE",
            "picture 1.0.0": "terms of picture", "Rust's standard library, LLVM's compiler-rt and libunwind (with Rust)": "Apache License",
            "LLVM's compiler-rt and libunwind (with Rust)": "---- LLVM Exceptions ----", "musl": "musl as a whole is licensed under the following standard MIT license:"})
        self.assertIn("Copyright © 2005-2020 Rich Felker, et al.", text)
        self.assertEqual(text.count("This software is based in part on the work of the Independent JPEG Group."), 1)
        self.assertNotIn("not a licence", text)

    def test_the_order_cargo_lists_things_in_does_not_matter(self):
        self.assertEqual(self.collect().returncode, 0)
        first = self.out.read_bytes()
        turned = self.ws.metadata()
        turned["packages"].reverse()
        turned["resolve"]["nodes"].reverse()
        for node in turned["resolve"]["nodes"]:
            node["deps"].reverse()
        self.assertEqual(self.collect(turned).returncode, 0)
        self.assertEqual(self.out.read_bytes(), first)

    def test_a_crate_without_a_text_stops_the_build(self):
        (self.tmp / "registry/deep-1.0.0/COPYING").unlink()
        self.refused("deep 1.0.0 (Zlib) comes without a licence text", "board-licenses.py")

    def test_terms_at_the_head_of_the_source_are_a_text(self):
        source = self.ws.crate("codes", "MIT", deps=[]) / "src/lib.rs"
        self.ws.nodes["alpha"].append({"pkg": "codes", "dep_kinds": [{"kind": None}]})
        source.write_text("/* \n * Codes. (MIT License)\n */\nuse x;\n")
        self.refused("codes 1.0.0 (MIT) comes without a licence text")
        source.write_text("/* \n * Codes\n * \n * Copyright (c) The codes project. (MIT License)\n * \n * Permission is hereby granted,\n * - to all\n */\nuse x;\n")
        self.assertEqual(self.collect().returncode, 0)
        self.assertIn("\nCodes\n\nCopyright (c) The codes project. (MIT License)\n\nPermission is hereby granted,\n- to all\n", self.out.read_text())

    def test_an_empty_text_is_no_text(self):
        (self.tmp / "registry/deep-1.0.0/COPYING").write_text("\n  \n")
        self.refused("empty licence text", "deep-1.0.0")

    def test_foreign_code_in_the_workspace_needs_its_own_text(self):
        self.ws.packages[1]["license"] = "MIT"
        self.refused("own-part 1.0.0 is under MIT")
        (self.tmp / "board/crates/own-part-1.0.0/LICENSE").write_text("terms of own-part")
        self.assertEqual(self.collect().returncode, 0)
        self.assertIn("terms of own-part", self.out.read_text())

    def test_the_web_apps_font_comes_with_its_licence(self):
        web = self.tmp / "board/web"
        web.mkdir()
        (web / "app.js").write_text("x")
        self.assertEqual(self.collect().returncode, 0)
        self.assertNotIn("font", self.out.read_text())
        self.out.unlink()
        (web / "saira.woff2").write_bytes(b"\x00\x01")
        self.refused("saira.woff2", "font without a licence text")
        (web / "saira-OFL.txt").write_text("SIL OPEN FONT LICENSE")
        self.assertEqual(self.collect().returncode, 0)
        self.assertRegex(self.out.read_text(), r"={100}\nthe web app's font \(saira\.woff2\)\n={100}\n\nSIL OPEN FONT LICENSE")

    def test_missing_or_strange_input_is_one_sentence(self):
        (self.ws.sysroot / "share/doc/rust/licenses/LLVM-exception.txt").unlink()
        self.refused("LLVM-exception.txt")
        self.ws.packages[0]["name"] = "something-else"
        self.refused("the workspace has no package polyseat-board")
        res = self.collect({"packages": []})
        self.assertEqual((res.returncode, res.stderr), (2, "BLOCKED: cargo metadata has no 'resolve'\n"))


RUSTC = '''#!/bin/sh
case "$*" in
  --version) echo "$(cat "$HOME/rustc-version")" ;;
  '--print sysroot') echo "$HOME/sysroot" ;;
esac
'''
# Cargo: writes down how it was called and "builds" a shell script, which can answer `version`.
CARGO = '''#!/bin/sh
{ printf 'call %s\\n' "$*"; pwd; env | LC_ALL=C sort; echo; } >> "$HOME/calls"
[ ! -e "$HOME/fail-$1" ] || { echo "error: $1 failed" >&2; exit 101; }
case "$1" in
  build)
    d="$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release"; mkdir -p "$d"
    cp "$HOME/program" "$d/polyseat-board"; chmod 0755 "$d/polyseat-board" ;;
  metadata) cat "$HOME/metadata.json" ;;
esac
'''
READELF = '''#!/bin/sh
cat "$HOME/elf"
'''
STATIC = """ELF Header:
  Type:                              DYN (Position-Independent Executable file)
  Machine:                           Advanced Micro Devices X86-64
Program Headers:
  LOAD           0x000000 0x0000000000000000 0x0000000000000000 0x1 0x1 R   0x1000
Dynamic section at offset 0x1 contains 2 entries:
  0x000000006ffffffb (FLAGS_1)            Flags: PIE
"""


class BuildScriptTests(Temp):
    def setUp(self):
        super().setUp()
        self.home, self.repo, self.out = self.tmp / "home", self.tmp / "re po", self.tmp / "out"
        for d in (self.home / "bin", self.repo / "unraid/scripts", self.repo / "unraid/board", self.out):
            d.mkdir(parents=True)
        for f in ("build-board.sh", "board-licenses.py"):
            shutil.copy(SCRIPTS / f, self.repo / "unraid/scripts" / f)
        (self.repo / "unraid/board/rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\ncomponents = ["clippy"]\n')
        self.ws = Workspace(self.tmp / "ws")
        self.ws.crate("polyseat-board", "GPL-3.0-or-later", own=True)
        (self.home / "metadata.json").write_text(json.dumps(self.ws.metadata()))
        shutil.copytree(self.ws.sysroot, self.home / "sysroot")
        shutil.copy(self.ws.own, self.repo / "LICENSE")
        for name, text in (("rustc", RUSTC), ("cargo", CARGO), ("readelf", READELF)):
            (self.home / "bin" / name).write_text(text)
            (self.home / "bin" / name).chmod(0o755)
        (self.home / "rustc-version").write_text("rustc 1.99.1 (0123456789 2026-10-01)\n")
        (self.home / "elf").write_text(STATIC)
        self.program()

    def program(self, version="0.3.0", more=""):
        (self.home / "program").write_text(f"#!/bin/sh\n[ \"$1\" = version ] && printf '%s\\n' '{version}'\n# {more}\n")

    def build(self, *args, **env):
        return subprocess.run(["sh", str(self.repo / "unraid/scripts/build-board.sh"), *(args or [str(self.out)])], cwd=self.tmp, text=True,
                              env={"PATH": f"{self.home}/bin:{Path(sys.executable).parent}:/usr/bin:/bin", "HOME": str(self.home), **env},
                              capture_output=True, check=False)

    def calls(self):
        """verb -> (arguments, directory, environment)"""
        found = {}
        for call in (self.home / "calls").read_text().strip("\n").split("\n\n"):
            line, cwd, *env = call.splitlines()
            args = line.split()[1:]
            found[args[0]] = (args[1:], cwd, dict(e.split("=", 1) for e in env))
        return found

    def refused(self, needle, *args, **env):
        before = tree(self.out)
        res = self.build(*args, **env)
        self.assertEqual(res.returncode, 2, res.stdout + res.stderr)
        self.assertIn(needle, res.stderr)
        self.assertEqual(tree(self.out), before, "what was there before stays")
        self.assertEqual([p.name for p in self.out.iterdir() if p.is_dir()], [])

    def test_the_four_files_belong_together(self):
        res = self.build()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(sorted(p.name for p in self.out.iterdir()), OUTPUT)
        self.assertEqual((self.out / "polyseat-board").read_bytes(), (self.home / "program").read_bytes())
        self.assertEqual((self.out / "polyseat-board.version").read_text(), "0.3.0\n")
        self.assertTrue((self.out / "polyseat-board.licenses.txt").read_text().startswith("polyseat-board 1.0.0 is free software"))
        self.assertEqual({p.name: stat.S_IMODE(p.stat().st_mode) for p in self.out.iterdir()},
                         {"SHA256SUMS": 0o644, "polyseat-board": 0o755, "polyseat-board.licenses.txt": 0o644, "polyseat-board.version": 0o644})
        sums = dict(reversed(l.split("  ")) for l in (self.out / "SHA256SUMS").read_text().splitlines())
        self.assertEqual(sums, {f: hashlib.sha256((self.out / f).read_bytes()).hexdigest() for f in OUTPUT[1:]})
        self.assertEqual(res.stdout, (self.out / "SHA256SUMS").read_text())

    def test_compiled_offline_from_the_lock_file_and_in_an_environment_of_its_own(self):
        cargo_home, target = self.tmp / "cargo home", self.tmp / "target"
        res = self.build(CARGO_HOME=str(cargo_home), CARGO_TARGET_DIR=str(target), RUSTFLAGS="-C target-cpu=native", CFLAGS="-march=native",
                         CARGO_PROFILE_RELEASE_OPT_LEVEL="3", CARGO_INCREMENTAL="1", https_proxy="http://proxy.invalid")
        self.assertEqual(res.returncode, 0, res.stderr)
        calls = self.calls()
        self.assertEqual(list(calls), ["fetch", "build", "metadata"])
        # only the download sees what the environment says
        self.assertEqual(calls["fetch"][0], ["--locked"])
        self.assertEqual(calls["fetch"][2]["https_proxy"], "http://proxy.invalid")
        args, cwd, env = calls["build"]
        self.assertEqual(args, ["--release", "--locked", "--offline", "--target", TARGET, "-p", "polyseat-board"])
        self.assertEqual(cwd, str(self.repo / "unraid/board"))
        self.assertEqual({k: v for k, v in env.items() if k not in ("PWD", "SHLVL", "_", "OLDPWD")}, {
            "PATH": env["PATH"], "HOME": str(self.home), "LC_ALL": "C", "CARGO_HOME": str(cargo_home), "CARGO_TARGET_DIR": str(target),
            "CC_x86_64_unknown_linux_musl": "gcc",
            "CARGO_ENCODED_RUSTFLAGS": "\x1f".join((f"--remap-path-prefix={self.repo}/unraid/board=board",
                                                    f"--remap-path-prefix={cargo_home}=cargo", f"--remap-path-prefix={target}=target"))})
        self.assertEqual(calls["metadata"][0], ["--format-version", "1", "--locked", "--offline", "--filter-platform", TARGET])

    def test_the_toolchain_is_the_pinned_one(self):
        for other in ("rustc 1.99.10 (0123456789 2026-10-01)", "rustc 1.98.0 (0123456789 2026-10-01)", ""):
            with self.subTest(other=other):
                (self.home / "rustc-version").write_text(other + "\n")
                self.refused("the board needs Rust 1.99.1")
        self.assertFalse((self.home / "calls").exists(), "nothing was compiled")
        (self.repo / "unraid/board/rust-toolchain.toml").write_text("[toolchain]\n")
        self.refused("pins no toolchain")

    def test_a_program_that_needs_the_hosts_libraries_is_refused(self):
        self.assertEqual(self.build().returncode, 0)
        self.program("0.4.0")
        for line, needle in (("  INTERP         0x000318 0x0000000000000318 0x318 0x1c 0x1c R 0x1\n", "not static"),
                             (" 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\n", "not static")):
            with self.subTest(line=line):
                (self.home / "elf").write_text(STATIC + line)
                self.refused(needle)
        (self.home / "elf").write_text(STATIC.replace("Advanced Micro Devices X86-64", "AArch64"))
        self.refused("not for x86-64")
        self.assertEqual((self.out / "polyseat-board.version").read_text(), "0.3.0\n")

    def test_a_path_of_this_machine_in_the_program_is_refused(self):
        target = self.repo / "unraid/board/target"
        for path in (f"{self.repo}/unraid/board/crates/x.rs", f"{self.home}/.cargo/registry/src/y.rs", f"{target}/release/build/z.rs"):
            with self.subTest(path=path):
                self.program(more=path)
                self.refused("contains a path of this machine")
        self.program(more="cargo/registry/src/y.rs board/crates/x.rs target/release")
        self.assertEqual(self.build().returncode, 0)

    def test_a_program_without_a_usable_version_is_refused(self):
        for version in ("", "0.3.0; true", '0.3.0"', "0.3.0\n0.3.1"):
            with self.subTest(version=version):
                self.program(version)
                self.refused("no usable version")

    def test_a_failed_step_leaves_the_build_before_alone(self):
        self.assertEqual(self.build().returncode, 0)
        before = tree(self.out)
        self.program("0.4.0")
        for step in ("fetch", "build", "metadata"):
            with self.subTest(step=step):
                (self.home / f"fail-{step}").touch()
                res = self.build()
                self.assertNotEqual(res.returncode, 0)
                self.assertEqual(tree(self.out), before)
                self.assertEqual(sorted(p.name for p in self.out.iterdir()), OUTPUT)
                (self.home / f"fail-{step}").unlink()
        self.assertEqual(self.build().returncode, 0)
        self.assertEqual((self.out / "polyseat-board.version").read_text(), "0.4.0\n")

    def test_the_output_directory_must_be_a_real_one(self):
        link = self.tmp / "link"
        link.symlink_to(self.out)
        for args in ([str(link)], [str(self.tmp / "nowhere")], [str(self.out), "x"]):
            with self.subTest(args=args):
                self.refused("OUTDIR", *args)
        self.assertIn("[ ! -e /etc/unraid-version ] || die 'never build on Unraid'", (SCRIPTS / "build-board.sh").read_text())


class PackageWithBoardTests(Temp):
    BASE = "usr/local/emhttp/plugins/polyseat-unraid"
    NAME = "polyseat-unraid-2026.12.24-noarch-1.txz"

    def setUp(self):
        super().setUp()
        self.board = self.tmp / "bo ard"
        self.board.mkdir()
        (self.board / "polyseat-board").write_bytes(b"\x7fELF the program")
        (self.board / "polyseat-board").chmod(0o700)
        (self.board / "polyseat-board.version").write_text("0.3.0\n")
        (self.board / "polyseat-board.licenses.txt").write_text("texts\n")
        self.sums()

    def sums(self, files=("polyseat-board", "polyseat-board.licenses.txt", "polyseat-board.version")):
        (self.board / "SHA256SUMS").write_text("".join(f"{hashlib.sha256((self.board / f).read_bytes()).hexdigest()}  {f}\n" for f in files))

    def build(self, board="polyseat-board", mode="owner", gate="canary", out="out", helper=None, **kw):
        out, stage = self.tmp / out, self.tmp / "stage"
        out.mkdir(exist_ok=True)
        stage.mkdir(exist_ok=True)
        env = {"PATH": os.environ["PATH"], "TMPDIR": str(stage), "POLYSEAT_APPROVAL_MODE": mode}
        if board is not None:
            env["POLYSEAT_BOARD"] = str(self.board / board)
        if helper is not None:
            env["POLYSEAT_HELPER"] = str(helper)
        res = subprocess.run([str(SCRIPTS / "build-plugin-package.sh"), "2026.12.24", str(out), gate], capture_output=True, text=True, env=env,
                             cwd=self.tmp, check=False, **kw)
        self.assertEqual(list(stage.iterdir()), [], "no staging directory stays")
        return res, out / self.NAME

    def test_the_program_is_in_the_package_and_pinned_in_its_controller(self):
        res, package = self.build()
        self.assertEqual(res.returncode, 0, res.stderr)
        with tarfile.open(package, "r:xz") as tar:
            members = {m.name: m for m in tar.getmembers()}
            inside = {n: (oct(m.mode), tar.extractfile(m).read()) for n, m in members.items() if n.startswith(f"{self.BASE}/bin/")}
            ctl = tar.extractfile(members[f"{self.BASE}/scripts/polyseatctl"]).read().decode()
        self.assertEqual(inside, {f"{self.BASE}/bin/polyseat-board": ("0o755", b"\x7fELF the program"),
                                  f"{self.BASE}/bin/polyseat-board.licenses.txt": ("0o644", b"texts\n")})
        self.assertEqual(members[f"{self.BASE}/bin"].mode, 0o755)
        # gate, mode and the two pins: nothing else in the controller differs from the committed source
        sha = hashlib.sha256(b"\x7fELF the program").hexdigest()
        changed = [(a, b) for a, b in zip(CTL.read_text().splitlines(), ctl.splitlines(), strict=True) if a != b]
        self.assertEqual([b.split("   #")[0] for _, b in changed],
                         ['POLYSEAT_RELEASE_GATE="canary"', 'POLYSEAT_APPROVAL_MODE="owner"', f'BOARD_SHA256="{sha}"', 'BOARD_VERSION="0.3.0"'])
        self.assertEqual([a for a, _ in changed[2:]], ['BOARD_SHA256=""', 'BOARD_VERSION=""'])

    def test_the_helper_for_android_lies_next_to_the_program(self):
        apk = self.tmp / "he lper.apk"
        apk.write_bytes(b"PK\x03\x04 the app")
        apk.chmod(0o600)
        res, package = self.build(helper=apk)
        self.assertEqual(res.returncode, 0, res.stderr)
        with tarfile.open(package, "r:xz") as tar:
            inside = {m.name.rsplit("/", 1)[1]: oct(m.mode) for m in tar.getmembers() if m.name.startswith(f"{self.BASE}/bin/")}
            self.assertEqual(tar.extractfile(f"{self.BASE}/bin/polyseat-helper.apk").read(), b"PK\x03\x04 the app")
        self.assertEqual(inside, {"polyseat-board": "0o755", "polyseat-board.licenses.txt": "0o644", "polyseat-helper.apk": "0o644"})
        # the board looks for this very name
        self.assertIn('const APK: &str = "polyseat-helper.apk";', (ROOT / "board/crates/board/src/web.rs").read_text())

        page, link = self.tmp / "page.apk", self.tmp / "link.apk"
        page.write_text("<html>")
        link.symlink_to(apk)
        for helper, board, needle in ((page, "polyseat-board", "is not an APK"), (link, "polyseat-board", "missing"),
                                      (self.tmp / "nowhere.apk", "polyseat-board", "missing"), (apk, None, "needs POLYSEAT_BOARD")):
            with self.subTest(needle=needle, helper=helper.name):
                res, package = self.build(helper=helper, board=board, out="other")
                self.assertEqual(res.returncode, 2, res.stdout)
                self.assertIn(needle, res.stderr)
                self.assertFalse(package.exists())

    def test_without_the_program_the_package_is_what_it_was(self):
        res, package = self.build(board=None)
        self.assertEqual(res.returncode, 0, res.stderr)
        with tarfile.open(package, "r:xz") as tar:
            self.assertFalse([m.name for m in tar.getmembers() if "/bin" in m.name])
            ctl = tar.extractfile(f"{self.BASE}/scripts/polyseatctl").read().decode()
        self.assertEqual(re.findall(r"^BOARD_(?:SHA256|VERSION)=.*$", ctl, re.MULTILINE), ['BOARD_SHA256=""', 'BOARD_VERSION=""'])
        # committed sources never carry a pin: the package build fills it in, next to the program it belongs to
        self.assertEqual(re.findall(r"^BOARD_(?:SHA256|VERSION)=.*$", CTL.read_text(), re.MULTILINE), ['BOARD_SHA256=""', 'BOARD_VERSION=""'])
        self.assertFalse((ROOT / "plugin/src/emhttp/bin").exists())

    def test_the_same_program_gives_the_same_package(self):
        packages = [self.build(out=f"out{mask}", umask=mask)[1].read_bytes() for mask in (0o077, 0o002)]
        self.assertEqual(packages[0], packages[1])

    def test_a_signed_build_does_not_take_it(self):
        for gate in ("closed", "test-host"):
            res, package = self.build(mode="signed", gate=gate)
            self.assertEqual(res.returncode, 2)
            self.assertIn("a signed build cannot use the phone board", res.stderr)
            self.assertFalse(package.exists())

    def test_only_what_the_build_script_wrote_is_taken(self):
        def lost(f):
            (self.board / f).unlink()

        def link(f):
            (self.board / f).rename(self.tmp / f)
            (self.board / f).symlink_to(self.tmp / f)

        def changed():
            (self.board / "polyseat-board").write_bytes(b"\x7fELF another program")

        def version(text):
            (self.board / "polyseat-board.version").write_text(text)
            self.sums()

        cases = [(lambda do=do, f=f: do(f), "missing for the phone board") for do in (lost, link) for f in OUTPUT]
        cases += [(changed, "do not match"), (lambda: self.sums(("polyseat-board",)), "does not list"),
                  (lambda: (self.board / "SHA256SUMS").write_text(""), "does not list")]
        cases += [(lambda v=v: version(v), "no usable version") for v in ("", "0.3.0\n0.3.1\n", '0.3.0"\n', "0.3.0/w x\n", "$(id)\n")]
        for number, (spoil, needle) in enumerate(cases):
            with self.subTest(number=number, needle=needle):
                saved = tree(self.board)
                spoil()
                res, package = self.build()
                self.assertEqual(res.returncode, 2, res.stdout)
                self.assertIn(needle, res.stderr)
                self.assertFalse(package.exists())
                shutil.rmtree(self.board)
                self.board.mkdir()
                for name, (body, _) in saved.items():
                    (self.board / name).write_bytes(body)
        self.assertEqual(self.build()[0].returncode, 0, "the last state was good again")
        res, _ = self.build(board="SHA256SUMS", out="other")
        self.assertIn("must be the path of the polyseat-board", res.stderr)


if __name__ == "__main__":
    unittest.main()
