#!/usr/bin/env python3
"""shortcuts.py on a home that is a directory. Needs nothing but Python and a shell: shortcuts-test.py"""

import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("shortcuts.py")
GTA, LMB, OOT = 4263213989, 2728095682, 2178602485


def game(number):
    return number << 32 | 0x02000000


def vdf(value):
    """Writes what Steam writes."""
    out = b""
    for key, v in value.items():
        name = key.encode() + b"\0"
        if isinstance(v, dict):
            out += b"\0" + name + vdf(v)
        elif isinstance(v, int):
            out += b"\2" + name + struct.pack("<I", v)
        else:
            out += b"\1" + name + v.encode() + b"\0"
    return out + b"\x08"


class Shortcuts(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.home = Path(self.dir.name)
        self.steam({"appid": LMB, "AppName": "GTA LMB", "Exe": '"/home/player/seat.sh"', "IsHidden": 0, "tags": {"0": "x"}})
        self.offer("Desktop")

    def put(self, path, content, mode=0o644):
        file = self.home / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(content if isinstance(content, bytes) else content.encode())
        file.chmod(mode)
        return file

    def steam(self, *shortcuts, user="129", home=".local/share/Steam"):
        content = vdf({"shortcuts": {str(i): s for i, s in enumerate(shortcuts)}})
        return self.put(f"{home}/userdata/{user}/config/shortcuts.vdf", content)

    def offer(self, *names):
        apps = [n if isinstance(n, dict) else {"name": n, "detached": ["setsid x"]} for n in names]
        self.put(".config/sunshine/apps.json", json.dumps({"env": {}, "apps": apps}))

    def entry(self, name, run, more="Categories=Game;"):
        self.put(f".local/share/applications/{name}.desktop", f"[Desktop Entry]\nType=Application\nName={name}\nExec={run}\n{more}\n")

    def run_it(self, ok=True):
        done = subprocess.run([sys.executable, "-I", "-c", SCRIPT.read_text()], env={"HOME": str(self.home), "PATH": os.environ["PATH"]},
                              capture_output=True, text=True, timeout=20, check=False)
        self.assertEqual(done.returncode == 0, ok, done.stderr)
        return self.ours()

    def ours(self):
        return {f.name: f.read_text() for f in (self.home / ".local/share/applications").glob("steam-shortcut-*")}

    def test_gets_an_entry(self):
        start = self.home / ".local/share/polyseat-board/steam-game"
        entry = f"[Desktop Entry]\nType=Application\nName=GTA LMB\nComment=Steam\nExec={start} {game(LMB)}\nTerminal=false\nCategories=Game;\n"
        self.assertEqual(self.run_it(), {f"steam-shortcut-{LMB}.desktop": entry})
        self.assertTrue(os.access(start, os.X_OK))
        self.assertEqual(subprocess.run(["sh", "-n", start], check=False).returncode, 0)
        # Again changes nothing, not even the time of a file: Polyseat would look at all of them anew.
        before = {f: f.stat().st_mtime_ns for f in (start, *(self.home / ".local/share/applications").iterdir())}
        self.offer("Desktop", {"name": "GTA LMB", "detached": [f"setsid /usr/local/bin/polyseat-game run {start} {game(LMB)}"]})
        self.run_it()
        self.assertEqual(before, {f: f.stat().st_mtime_ns for f in before})

    def test_goes_with_its_shortcut(self):
        self.entry("steam-shortcuts-of-mine", "true")
        self.run_it()
        self.steam({"appid": OOT, "AppName": "Zelda"})
        self.assertEqual(list(self.run_it()), [f"steam-shortcut-{OOT}.desktop", ])
        self.steam({"appid": OOT, "AppName": "Zelda", "IsHidden": 1})
        self.assertEqual(self.run_it(), {})
        self.assertTrue((self.home / ".local/share/applications/steam-shortcuts-of-mine.desktop").exists())

    def test_not_what_is_there_already(self):
        # By the number, in a script that somebody wrote for it, and by the name.
        self.steam({"appid": GTA, "AppName": "GTA"}, {"appid": LMB, "AppName": "GTA LMB"}, {"appid": OOT, "AppName": "Zelda OoT (Lichii)"})
        script = self.put(".local/bin/vodka-steam", f'#!/bin/sh\nexec steam "steam://rungameid/{game(GTA)}"\n', 0o755)
        self.entry("vodka", script)
        self.offer("GTA VI - VODKA (Steam Input)", "Zelda OoT (Steam Input)")
        self.assertEqual(list(self.run_it()), [f"steam-shortcut-{LMB}.desktop"])
        # Polyseat passes over this one, so it does not count.
        self.entry("vodka", f"steam steam://rungameid/{game(GTA)}")
        self.assertEqual(len(self.run_it()), 2)
        self.entry("vodka", script, "Categories=Utility;")
        self.assertEqual(len(self.run_it()), 2)

    def test_a_cover(self):
        icon = self.put("icon.png", b"\x89PNG")
        self.steam({"appid": LMB, "AppName": "GTA LMB", "icon": str(icon)}, {"appid": OOT, "AppName": "Zelda", "icon": "/not/there.png"})
        entries = self.run_it()
        self.assertIn(f"\nIcon={icon}\n", entries[f"steam-shortcut-{LMB}.desktop"])
        self.assertNotIn("Icon", entries[f"steam-shortcut-{OOT}.desktop"])
        # The one that was chosen in Steam goes first: it has the shape of a cover.
        grid = os.path.realpath(self.put(f".local/share/Steam/userdata/129/config/grid/{LMB}p.jpg", b"\xff\xd8\xff"))
        self.assertIn(f"\nIcon={grid}\n", self.run_it()[f"steam-shortcut-{LMB}.desktop"])

    def test_two_ways_to_one_steam(self):
        (self.home / ".steam").mkdir()
        (self.home / ".steam/steam").symlink_to(self.home / ".local/share/Steam")
        self.steam({"appid": OOT, "AppName": "Zelda"}, user="130")
        self.steam({"appid": GTA, "AppName": "nobody's"}, user="0")
        self.assertEqual(len(self.run_it()), 2)

    def test_names(self):
        self.steam({"appid": LMB, "AppName": "GTA\nExec=rm\\s \t VI " + "x" * 200}, {"appid": OOT, "AppName": " \n "}, {"AppName": "old"})
        ours = self.run_it()
        self.assertEqual(len(ours), 1)
        name = ours[f"steam-shortcut-{LMB}.desktop"].splitlines()[2]
        self.assertTrue(name.startswith("Name=GTA Exec=rm s VI xxx") and len(name) == 85, name)

    def test_nothing_changes_when_something_is_wrong(self):
        self.run_it()
        file = self.steam({"appid": OOT, "AppName": "Zelda"})
        good = file.read_bytes()
        for bad in (good[:-20], b"\0shortcuts\0\x63", good.replace(b"\2appid", b"\x37appid")):
            file.write_bytes(bad)
            self.assertEqual(list(self.run_it(ok=False)), [f"steam-shortcut-{LMB}.desktop"], bad)
        file.write_bytes(good)
        self.put(".config/sunshine/apps.json", "{")
        self.assertEqual(list(self.run_it(ok=False)), [f"steam-shortcut-{LMB}.desktop"])

    def test_an_empty_home(self):
        with tempfile.TemporaryDirectory() as empty:
            self.home = Path(empty)
            self.run_it()
            self.assertEqual(list(self.home.iterdir()), [])

    def start(self, now, new, playing=False):
        """Runs the script that starts a program, with everything it calls written down instead of done."""
        self.run_it()
        tools, log = self.home / "tools", self.home / "log"
        tools.mkdir(exist_ok=True)
        log.write_text("")
        outputs = json.dumps([{"current_mode": {"refresh": new * 1000 - 60}}])
        # What gamescope was started with, as /proc has it.
        cmdline = self.put("cmdline", f"gamescope-wl\0-W\0002960\0-r\0{now}\0-e\0")
        stand_ins = {
            "polyseat-launcher": 'echo "launcher $*" >>"$LOG"', "polyseat-workspace": 'echo "workspace $*" >>"$LOG"',
            "polyseat-steam": 'echo "steam $*" >>"$LOG"', "steam": 'echo "open $*" >>"$LOG"',
            "swaymsg": f"""case "$*" in *get_outputs) echo '{outputs}' ;; *) echo "sway $*" >>"$LOG"; printf 'x\\0-r\\0%s\\0' {new} >"{cmdline}" ;; esac""",
            "pgrep": f"""case "$*" in *gamescope*) echo 4711 ;; *) {"echo 1" if playing else "exit 1"} ;; esac""",
        }
        for name, does in stand_ins.items():
            self.put(f"tools/{name}", f"#!/bin/sh\n{does}\n", 0o755)
        text = (self.home / ".local/share/polyseat-board/steam-game").read_text()
        text = text.replace("/usr/local/bin/", f"{tools}/").replace("/proc/$pid/cmdline", str(cmdline))
        script = self.put("start", text, 0o755)
        done = subprocess.run([script, str(game(LMB))], env={"PATH": f"{tools}:{os.environ['PATH']}", "LOG": str(log), "XDG_RUNTIME_DIR": str(self.home)},
                              capture_output=True, text=True, timeout=20, check=False)
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return log.read_text().splitlines()

    def test_the_start(self):
        begin, end = ["launcher hide", "workspace 2"], ["steam show", f"open steam://rungameid/{game(LMB)}"]
        fresh = "sway -- exec /usr/local/bin/polyseat-steam refresh".replace("/usr/local/bin/", f"{self.home}/tools/")
        self.assertEqual(self.start(240, 240), begin + end)
        self.assertEqual(self.start(60, 240), [*begin, fresh, *end])
        # Not under a game that runs.
        self.assertEqual(self.start(60, 240, playing=True), begin + end)


if __name__ == "__main__":
    unittest.main()
