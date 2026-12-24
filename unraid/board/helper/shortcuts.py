# Gives the programs that a player added to Steam themselves an entry of their own in the seat.
#
# Polyseat asks Steam for the games it has installed, and these are not among them: Steam keeps them
# in shortcuts.vdf and tells nobody. What Polyseat does collect are entries for the desktop, so this
# writes one for each. From there they get into the seat's menu, into Moonlight's list, into Polyseat's
# own page and onto the board.
#
# The board runs this in the seat, as the player, when a seat starts and when that file has changed.
# README.md has the rest.
import json
import os
import re
import shutil
import struct

HOME = os.path.expanduser("~")
STEAM = (".local/share/Steam", ".steam/steam")
ENTRIES = HOME + "/.local/share/applications"
MOONLIGHT = HOME + "/.config/sunshine/apps.json"
# What the entries of this script are called, so that it finds them again.
OURS = "steam-shortcut-"
START = HOME + "/.local/share/polyseat-board/steam-game"
LIMIT = 1 << 20

# Polyseat passes over an entry that names steam:// itself, because it takes that for one of the games
# Steam has told it about. That is why there is a file in between.
#
# Steam comes up with the seat, before anybody looks, and its gamescope keeps the rate of that moment.
# A game would then stay at 60 Hz on a screen that shows 120. Polyseat has a command that starts Steam
# anew at the rate of now. It goes through sway: as a child of this script Steam would end with the
# game when somebody quits that in Moonlight.
SCRIPT = r"""#!/bin/sh
# Written by the Polyseat board: starts a program that was added to Steam by hand. steam-game NUMBER
set -eu
: "${XDG_RUNTIME_DIR:=/run/user/$(id -u)}"
export XDG_RUNTIME_DIR
if [ ! -S "${SWAYSOCK:-}" ]; then
    SWAYSOCK=$(ls -t "$XDG_RUNTIME_DIR"/sway-ipc.* 2>/dev/null | head -n 1)
    export SWAYSOCK
fi
wanted() {
    swaymsg -r -t get_outputs 2>/dev/null | python3 -c '
import json, sys
print(next(round(o["current_mode"]["refresh"] / 1000) for o in json.load(sys.stdin) if o.get("current_mode")))' 2>/dev/null
}
has() {
    pid=$(pgrep -x gamescope-wl | head -n 1)
    [ -z "$pid" ] || tr '\0' '\n' <"/proc/$pid/cmdline" | sed -n '/^-r$/{n;p;q;}'
}
rate() {
    now=$(has) new=$(wanted) || return 0
    if [ -z "$now" ] || [ -z "$new" ] || [ "$now" = "$new" ]; then return 0; fi
    # Never under a game that runs.
    if pgrep -f 'SteamLaunch AppId=' >/dev/null; then return 0; fi
    swaymsg -- exec '/usr/local/bin/polyseat-steam refresh' >/dev/null 2>&1 || return 0
    n=0
    while [ "$n" -lt 60 ] && [ "$(has)" != "$new" ]; do sleep 1 && n=$((n + 1)); done
}
/usr/local/bin/polyseat-launcher hide || true
/usr/local/bin/polyseat-workspace 2 || true
rate || true
/usr/local/bin/polyseat-steam show
exec steam "steam://rungameid/$1"
"""


def read(path, limit=LIMIT):
    try:
        # Not for ever, should it be a pipe.
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as f:
            return f.read(limit)
    except (OSError, ValueError):
        return b""


def text(path):
    return read(path, 1 << 16).decode("utf-8", "replace")


def entries():
    return sorted(os.listdir(ENTRIES)) if os.path.isdir(ENTRIES) else []


def write(path, content, mode=0o644):
    if text(path) == content and os.access(path, os.X_OK) == bool(mode & 0o100):
        return
    os.makedirs(os.path.dirname(path), exist_ok=True)
    new = path + ".new"
    with open(new, "w", encoding="utf-8") as f:
        f.write(content)
    os.chmod(new, mode)
    os.replace(new, path)


def tree(data):
    """Steam's binary format: a kind, a name, a value, and 8 at the end of every list."""
    numbers = {2: "<i", 3: "<f", 7: "<Q", 10: "<q"}

    def word(at):
        end = data.index(b"\0", at)
        return data[at:end].decode("utf-8", "replace"), end + 1

    def branch(at):
        found = {}
        while data[at] != 8:
            kind = data[at]
            name, at = word(at + 1)
            if kind == 0:
                found[name.lower()], at = branch(at)
            elif kind == 1:
                found[name.lower()], at = word(at)
            else:
                (found[name.lower()],) = struct.unpack_from(numbers[kind], data, at)
                at += struct.calcsize(numbers[kind])
        return found, at + 1

    return branch(0)[0]


def folders():
    """Where Steam keeps what belongs to its accounts. Both names usually lead to the same place."""
    found = {}
    for steam in STEAM:
        users = os.path.realpath(os.path.join(HOME, steam, "userdata"))
        for user in sorted(os.listdir(users)) if os.path.isdir(users) else []:
            if user.isdigit() and user != "0":
                found[os.path.join(users, user, "config")] = True
    return list(found)


def shortcuts():
    for folder in folders():
        data = read(folder + "/shortcuts.vdf")
        for one in tree(data).get("shortcuts", {}).values() if data else []:
            name = " ".join(re.sub(r"[\x00-\x1f\x7f\\]", " ", str(one.get("appname", ""))).split())[:80]
            if not name or not one.get("appid") or one.get("ishidden"):
                continue
            number = one["appid"] & 0xFFFFFFFF
            covers = [f"{folder}/grid/{number}p.{kind}" for kind in ("png", "jpg", "jpeg")]
            icon = [p for p in [*covers, str(one.get("icon", ""))] if os.path.isabs(p) and os.path.isfile(p)]
            yield number, name, icon[0] if icon and "\n" not in icon[0] else ""


def plain(name):
    """Two names for one thing: "Zelda (Steam Input)" is the "Zelda (Lichii)" of Steam."""
    bare = re.sub(r"\(.*?\)|\[.*?\]", "", name.lower())
    return "".join(c for c in bare or name.lower() if c.isalnum())


def started():
    """The scripts that other entries start. Whoever wrote one for a program of Steam's has made an entry for it already,
    and that one may do more than ours."""
    said = []
    for file in entries():
        if file.startswith(OURS) or not file.endswith(".desktop"):
            continue
        entry = text(f"{ENTRIES}/{file}")
        first = re.search(r'^Exec="?([^"\s]+)', entry, re.M)
        if first and re.search(r"^Categories=(.*;)?Game(;|$)", entry, re.M):
            said.append(text(shutil.which(first[1]) or ""))
    return "\n".join(said)


def offered():
    """The names in Moonlight's list, without those that come from here."""
    apps = json.loads(read(MOONLIGHT) or b"{}").get("apps", [])
    return {plain(a["name"]) for a in apps if START not in json.dumps([a.get("cmd"), a.get("detached")])}


def main():
    # All of it is known before anything is written: what cannot be read changes nothing.
    wanted, scripts, names = {}, started(), offered()
    for number, name, icon in shortcuts():
        game = number << 32 | 0x02000000
        if str(game) in scripts or plain(name) in names:
            continue
        lines = ["[Desktop Entry]", "Type=Application", f"Name={name}", "Comment=Steam", f"Exec={START} {game}"]
        lines += [f"Icon={icon}"] * bool(icon) + ["Terminal=false", "Categories=Game;"]
        wanted[f"{OURS}{number}.desktop"] = "\n".join(lines) + "\n"
    if wanted:
        write(START, SCRIPT, 0o755)
    for file, content in wanted.items():
        write(f"{ENTRIES}/{file}", content)
    for file in entries():
        if file.startswith(OURS) and file not in wanted:
            os.unlink(f"{ENTRIES}/{file}")


if __name__ == "__main__":
    main()
