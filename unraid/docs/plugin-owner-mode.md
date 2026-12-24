# Owner mode: playing from the Unraid WebUI (installed plugin)

Owner decisions of 2026-11-01: (1) an Unraid admin clicking in the WebUI replaces the signed per-session token, every
other protection stays; (2) a real plugin is installed on the flash; (3) after an Unraid reboot **nothing starts by
itself**, a session is started from the WebUI. Two things the owner added later are exceptions, each behind a switch of
its own that is off by default: the workloads daemon (`WORKLOADS_ENABLED`, see [workloads.md](workloads.md)) and the
phone board (`board-on`, see *The phone board* below).

Owner mode is a property of the **package build**, not a setting: `build-plugin-package.sh VERSION OUT canary` with
`POLYSEAT_APPROVAL_MODE=owner` writes `POLYSEAT_APPROVAL_MODE="owner"` into the controller. Owner mode exists only
with the canary gate; every other combination refuses all mutations. The committed source (and any build without the
variable) keeps `"signed"`: nothing in this document applies to it, and the signed path is unchanged.

## Workflow

| Step | What happens |
|---|---|
| Install | The `.plg` (packaging is not part of this change) puts the controller, WebUI and the files below on the flash. It must **not** call `activate --approve` any more: in owner mode that needs the host-local approval that only `play-start` writes. `recover --approve` and `uninstall --approve` stay possible (emergency teardown). |
| Start | WebUI → Polyseat card → **Start** (or `polyseatctl play-start` as root). See the sequence below. It returns as soon as polyseatd-play is launched. |
| More time | Card → **Extend** (**+30 min**, **+1 h**, **+2 h**), the phone board, or `polyseatctl play-extend MINUTES` as root: the session ends later, at most 24 h after its start. See *More time for a running session* below. |
| During | The card shows address, seats and the time left. Polyseat's own page (opened from the card) manages seats and pairing. |
| Stop | Card → **Stop** → confirm **Stop**, or `polyseatctl play-stop`. Seats stop in upstream's order, Incus gets its clean-stop record, the host is restored. The session also ends by itself when `PLAY_SESSION_HOURS` are over. |
| Array stop / shutdown | `event/stopping_svcs` asks a running session to stop and waits up to 5 minutes for it before Unraid unmounts the pools (`play-stop --wait 300`). Only then the emergency stop runs (`stop --emergency`). |
| Legacy `stop` | The plain service `stop` (an old button, an older caller) is **not** the hard stop in an owner build while a session runs: it first does `play-stop --wait 300` (see *The legacy stop*), and falls back to the emergency path only when the session does not end in that time. A signed build, and `stop --emergency`, keep the emergency path alone. |
| Plugin update | The `.plg`'s pre-flight refuses an install or upgrade while a play session runs or is starting/stopping (`play-status`: `running` or `busy`): *"Polyseat: stop the play session first (Incus tab)"* (since 2026.11.02.4). A running workloads daemon does not block it (see [workloads.md](workloads.md), *Plugin upgrades*). |
| Abnormal end | The card shows **Wiederherstellung nötig** with the reason and the **Wiederherstellen** button (typed confirmation `WIEDERHERSTELLEN`, or `polyseatctl play-recover` as root). Start stays refused until it has run. See *Recovery after an abnormal end* below. |
| Between sessions | A finished session leaves `canary-session.json`, `canary-guardian.pid`, `canary-emergency-stop` and `play-evidence/` in RAM. `play-start` removes the records (and keeps the last evidence as `play-evidence.last`) because it holds the lock and nothing runs; it **refuses** over `play-host.json`/`play-console.json` (unrestored host), a watchdog `.reason`, a live cgroup or daemon, and a persistent workspace without a valid clean-stop record; each of these refusals points at **Wiederherstellen**. Incus' own gate stays: no clean-stop record, no start. |
| Reboot | RAM is gone: the approval, the runtime slot, the staged seat image and daemon vanish with it, and the host is as Unraid boots it. `event/disks_mounted` runs `polyseatctl boot`, which in owner mode only verifies and logs. **Nothing starts**, except the workloads daemon and the phone board if the owner turned them on. A session that ended abnormally before the reboot still has no clean-stop record (it lives on the cache dataset); the card shows `no-clean-stop` and **Wiederherstellen** records it (the RAM records and cgroups are gone, so there is no host to restore). |
| Uninstall | `plugin remove` runs `uninstall --approve` (stops anything running, removes exactly the manifest-listed runtime files, the staged seat image and daemon, the subuid block). The phone board is stopped. Settings (the board's in `board/` too, with its connected devices), the Incus state and the game library are never removed. |

## What `play-start` does (root, owner mode, takes the controller lock)

1. Refuses if a session or Incus daemon runs, if another controller operation holds the lock, if an earlier session left
   host changes unrestored (`play-host.json`, `play-console.json`), if its evidence directory or cgroup is still there.
   It also runs the cheap prechecks of the session itself (staged daemon, password, LAN address, library dataset,
   budgets, CPU pinning syntax, GPU preflight), so a refusal reaches the admin instead of only the log.
2. Picks the runtime bundle on the flash (the highest `version` among complete, hash-named triples; an equal version with
   two different hashes is ambiguous and refused), verifies it exactly as `stage` does (archive hash, manifest, release
   signature, listing, member hashes, host compatibility) and hashes the seat image and the daemon bundle.
3. Writes the **host-local approval** `/var/run/polyseat-unraid/owner-approval.json` (root 0600).
4. `activate` if that bundle is not current; if it is current but its RAM slot is gone (after a reboot) the slot is
   rebuilt from the flash, as `boot` does in normal mode.
5. `seat-image-stage`, then `daemon-stage` (each only if the staged copy is not already the same bytes).
6. Launches `polyseatctl polyseatd-play --approve` detached (`setsid -f`, output appended to the controller log). The
   controller lock is handed to that process, so there is no window in which a second start could slip in. It returns
   at once: *"play session starting; watch the card"*.

The approval binds the host (DMI product UUID hash, as canary approvals do), the exact bundle, seat-image and daemon
SHA-256, the actions `stage activate seat-image-stage daemon-stage polyseatd-play`, and expires at
`now + PLAY_SESSION_HOURS * 3600` (setting 1..24, default 6). The signed cap of 6 hours (`PLAY_MAX_WINDOW`) is **raised
to 24 hours in owner mode only** (`PLAY_OWNER_MAX_WINDOW`), because otherwise the setting's range would be a lie and
there is no human to re-sign; the budget watchdog applies the same window. A signed build still caps at 6 hours.

## More time for a running session

`polyseatctl play-extend MINUTES` (root, owner mode, whole minutes from 1 to 720) moves the end of the running session.
The **Extend** buttons of the play card and the phone board call it. The answer, `{"ok":true,"expires_at":N}`, comes
only when the session itself shows the new end, which takes a few seconds. After 20 s it gives up, so a caller should
allow it 45 s.

- **At most 24 h after the start** (`PLAY_OWNER_MAX_WINDOW`). A longer wish is cut to that, and the answer says so with
  `"capped":true` and a `note`. The end never moves to an earlier time.
- **Only while a session is up.** While it still starts or already ends (a stop was requested, the memory floor was
  reached, its supervisor is gone), or with less time left than the clean stop needs (4 minutes), the call is refused
  and changes nothing.
- **The approval is the one place where the end is written.** `play-extend` replaces `owner-approval.json` with the same
  approval and a later `expires_at`. The three loops that bound a session (the session, the supervisor, the witness
  inside the workload's group) each look there once a round, and each takes a later end only while its old one has not
  passed, and never beyond the 24 h it was given at the start. A file that is missing or implausible changes nothing. A
  failure here can therefore shorten a session but never lengthen it, and whatever dies, the workload does not outlive
  its bound. The full argument stands next to `PLAY_END_SOURCE` in the controller.
- It needs no controller lock, because the session holds that for its whole life. Two calls at once are done one after
  the other, and the second adds to what the first one reached.
- Exit codes: 1 wrong use, 2 refused, 3 the session's end or approval cannot be read, 4 the session has not taken the
  new end in time (one that was started by an older controller never does), 7 another call is still at work.

## Debugging on the Intel iGPU

In **Incus → Overview** or **Seats**, choose **Intel iGPU debug** to run the existing seats on Tower's UHD 770.
The CLI equivalent is `polyseatctl play-start --intel`. Moonlight uses the same seat address and pairing.
The controller keeps the RTX available to the local AI and checks the Intel PCI device throughout the session.
On the first Intel start the daemon installs the seat's Intel media and Vulkan drivers. End the session with
**Stop**. The regular **Start** selects the RTX and restores the NVIDIA runtime, renderer and NVENC configuration
before bringing up the desktop. The selection applies to one session and all seats started in it.

## Sharing the RTX in regular play sessions

The seat GPU (`0000:01:00.0`) also serves the GamingVM and, on Tower, a local LLM server in Docker (Strata). Owner request
2026-11-04: a session or VM start takes it over cleanly instead of being refused.
- A Docker container carrying the label **`polyseat.gpu-yield=true`** gives the GPU up: regular `play-start` (and the session it
  launches) stops every running container with that label (`docker stop -t 30`, bounded at 90 s) right before the GPU
  preflight. The controller only stops such containers, it never starts one.
- While the RTX session runs, the hold file `/var/run/gpu-holds/polyseat-play` tells others that the GPU is taken; it is removed
  on every end of the session (clean, failure path, `play-recover`). The libvirt hook of the GPU VMs writes
  `/var/run/gpu-holds/vm-NAME` the same way; Strata's on-demand gate starts its server only while no hold exists and the
  GPU is bound to `nvidia`.
- The GPU preflight itself is unchanged: it still decides read-only, and refuses if anything else holds the GPU.

## Unraid's share defaults on the plugin's datasets

The persistent dataset (`/mnt/cache/polyseat`) and the game library (`LIBRARY_PATH`, default `/mnt/download/polyseat-games`)
must be `root:root` and writable by root only. Unraid's emhttpd can reset a share's top directory to `0777 nobody:users`
at array start (Tower 2026-11-04 after an unclean shutdown); every play and workloads start then refused. `boot`,
`play-start` and `workloads-start` take back exactly that default (`99 100 777` on a ZFS dataset's own mount point) to
`root:root 0755` and log it; any other owner or mode is left for the checks to refuse. Nothing below the top directory changes.

## The seats' storage: quota and snapshots

Both datasets need a ZFS quota, the controller refuses them without one. `cache/polyseat` also has to have 8 GiB free
(`PERSIST_MIN_FREE_KB`). With less no play session starts, and one that runs is stopped **hard** by its supervisor
(`resource-policy-or-budget`, then **Wiederherstellen**): whatever a game had not saved is lost. The phone board warns
below 12 GB.

**Snapshots count.** A snapshot keeps every block that has changed or gone since, and `quota` includes them. A backup that
takes one every night and does not remove the last one fills a dataset with games in it within days. On Tower four sets
held about 240 of 520 GB on 2026-12-24, because their removal had failed unnoticed. What to look at:

    zfs list -o name,quota,used,avail,usedbysnapshots cache/polyseat
    zfs list -t snapshot -o name,used,userrefs -r cache/polyseat

A snapshot that will not go (*dataset is busy*) is usually mounted: whoever opens `<dataset>/.zfs/snapshot/<name>` on the
host mounts it, and on Tower ZFS does not take that mount away again. `findmnt -t zfs | grep @` shows it, `umount` ends it.
A script that only wants to look does better with `unshare --mount` and `mount -t zfs -o ro <dataset>@<name>` on an empty
directory, which ends with the script.

## Keyboards, mice and controllers at the server

What is plugged into the server belongs to Unraid. A seat gets of it only what the owner names in `assign.json` next to
the plugin's settings, one entry for each USB device:

    [
      {"vendor": "1532", "product": "0226", "seat": "seat1"},
      {"vendor": "28de", "product": "1304", "seat": "seat1"}
    ]

- `vendor` and `product` are the ids that `lsusb` shows, four digits each and in small letters. `interfaces`, a list of
  USB interface numbers, limits an entry to these parts of the device.
- There is no page for it, the file is written by hand. The input broker of a running seat
  ([broker.py](../../spike/m2-input-broker/broker.py)) reads it twice a second, so a change needs no restart. Write the
  new file beside the old one and rename it, because half a file takes the devices away for a moment.
- **One mistake, and nobody gets anything:** a key it does not know, a capital letter in an id, a device that is listed
  twice. The seat's log on Polyseat's page says what is wrong.
- **One device can have two ids.** Many wireless mice have one through their receiver and another one on their own cable.
  Each needs an entry, or the seat loses the mouse as soon as it is plugged in to charge.

Polyseat's page shows every input the kernel makes of such a device. The phone board has a list with each device once,
under *Geräte*.

A game that runs hears of a controller that is switched on after it, or again, only while the phone board is turned on.
Without the board most Windows games have to be started anew then ([board.md](board.md), *What the board does in a seat
by itself*). That goes for the controllers of Moonlight as well, and without the board some of them never get into the
seat at all.

## Seats that nobody uses

*Seat standby (minutes)* in the settings (`PLAY_IDLE_STOP_MINUTES`; 0, the default, is never; locked while a session runs)
is polyseatd's own. It stops a seat after that many minutes in a row in which

- nobody streamed from it or had a connection open to Sunshine's port 47989 or 48010 in it, and
- nothing in it had a file open in the shared library or in Steam's own `steamapps`: a game from there, or a download.

A game from anywhere else, such as one that lies in the seat's home directory or belongs to another launcher, does not
count and ends with the seat. Whoever leaves such games running sets the standby to 0 or high enough. Moonlight cannot wake
a stopped seat. Polyseat's page and the phone board can, and the board also says until when a seat without a viewer runs.
A program that asks one of the two ports again and again, a monitor for instance, keeps the seat awake for good.

## Memory floor: the session ends gracefully first

A play session may load the host fully on purpose, but not to the point where Unraid itself is short of memory. The
supervisor (an independent process in its own cgroup, once a second) reads `MemAvailable`:

| `MemAvailable` | What happens |
|---|---|
| ≥ 4 GiB | nothing |
| < 4 GiB (`CANARY_HOST_MIN_AVAILABLE_KB`) | The supervisor writes `play-end-reason` (`memory-floor`) and then the session's own stop request (`polyseatd-stop`). The session ends exactly as `play-stop` ends it: polyseatd, the seats in upstream's halt order, the Incus clean stop, the host restore. No `.reason` is written (it would make every `incus` call of the stop fail). The card then says *Session wegen Speichermangel beendet*, and the next start needs nothing. |
| < 2 GiB (`CANARY_HOST_HARD_AVAILABLE_KB`) at any time | Hard stop at once: `cgroup.kill`, reason `memory-floor-hard`. 2 GiB is what the host needs to run the stop itself; below it there is no time to be gentle. |
| 90 s (`CANARY_FLOOR_GRACE_SECONDS`) after the first sample below 4 GiB, session still not gone | Hard stop, reason `memory-floor-timeout`. The bound holds even if the memory has recovered meanwhile. A stop that needs longer than 90 s (two seats at 40 s + 90 s each, worst case) is cut here, which is what the single floor did before. |

The thresholds are constants in the controller, not settings. The floor ends the **play session only**: the supervisor knows the play cgroup and its own session files and nothing else, so the permanent workloads daemon and its containers are never killed, asked to stop or touched by it (they do count in `MemAvailable`: a large dev box can make a session end early). Only play sessions behave like this; every other operation
keeps the single hard floor and its `resource-policy-or-budget` reason. A hard stop leaves what a killed session leaves; the
next section recovers from it.

## Recovery after an abnormal end

A session can end without its clean stop: the process hosting it is killed, the supervisor hard-stops it (memory,
`expired`, GPU taken by a VM, `resource-policy-or-budget`), or its graceful stop fails. polyseatd, incusd and the seats are
gone, but no Incus clean-stop record exists (Incus' own gate then refuses the next start, by design), and the console
guard, the CPU energy profile, a raised CPU power limit and the watchdog's `.reason` may be left behind.

`polyseatctl play-status` (and `polyseatd-status`) print one JSON line with a `state`: `idle`, `busy` (the controller lock is
held and no session status exists yet: starting, or another operation), `running` (the status file plus `state`) or
`needs-recovery` with a `reason`, plus `last_end` (how the last session ended). The exit code is unchanged: 0 only while a
session runs. `needs-recovery` is a fact, never a label: the watchdog's `.reason`, a `play-host.json`/`play-console.json`
that was not restored, the status file of a session that is gone, or a persistent workspace without a valid clean-stop record.
Reasons the card knows: `memory-floor`, `memory-floor-hard`, `memory-floor-timeout`, `expired`, `gpu-ownership-changed`,
`resource-policy-or-budget`, `host-not-restored`, `session-process-gone`, `no-clean-stop`, `unknown`.

The **Wiederherstellen** button is on the Polyseat card (Incus → Seats & pairing) **only** while the status says
`needs-recovery`, in an owner build, with the gate open. It runs `play-recover` (root, owner approval mode only: a signed
build refuses it; refused at once if anything holds the controller lock). It does exactly what the operator did by hand, in
this order, and nothing else:

1. **Prove that nothing can run:** no `incusd` and no `polyseatd` process; no process in any `lxc.payload.*` or `lxc.monitor.*`
   cgroup or in the plugin's own cgroups; no process still executing a binary of the runtime; neither polyseat cgroup exists;
   no mount at or below the persistent data directory.
2. **Prove the host can be restored exactly:** the persistent workspace is the validated one (`persist.json`); `play-host.json`
   is a record `play_host_on` wrote (its `pl1`, if any, is exactly `{"uw": "<digits>"}`; a console record without it is
   refused); if there is a console record, the staged
   `polyseat-console` exists and its bundle verifies, otherwise the recovery refuses and the console is not touched.
3. **Prove that no instance can autostart:** the names in `clean-stop.used.json` plus every directory under
   `storage-pools/default/containers` (all must be seat names; every one needs a plain `backup.yaml` whose own `container`
   block has exactly one `boot.autostart` that is the quoted string `"false"`, a matching `name`, and no other value in
   `expanded_config`). An instance of the last clean stop whose directory is gone is *not proven* and refuses.

All of that runs before anything changes, and every failure is logged; the card shows the first one and how many more the
log has. Only when everything passed: **restore the host** from `play-host.json` (`play_host_off`: CPU energy profile, CPU power limit PL1,
device-owner helper, udev rule and reload, `uhid` if the record says it was loaded, the console keyboard, sysrq), **look once
more** that nothing runs, **write `clean-stop.json`** (root 0600, the schema the controller writes, every instance
`Stopped`/`autostart "false"`, plus a `recovery` note saying what was verified; a valid record that is already there is kept),
and **clear** the watchdog's `.reason` and the session records (`canary-session.json`, the guardian and approval files,
`polyseatd.pid`, `polyseatd-status.json`, the stop request, `play-end-reason`). `play-last-end.json` keeps the reason for the
card; the evidence directory stays for the next start to rotate. The command is repeatable: a failed attempt changes nothing
before the host step, and a later one finds the same checks. `play-start` points at this button in every refusal that comes
from an abnormal end.

## Another Incus version: `runtime-upgrade` and `runtime-revert`

A workspace (play's `/mnt/cache/polyseat/incus`, workloads' `/mnt/cache/polyseat/workloads`) is opened only by the Incus version
in its record (`persist.json`, `workloads.json`), because Incus migrates its database forward by itself and never back. Both
workspaces share one runtime slot, so a bundle with another version concerns both at once. Until 2026-12 a newer bundle on the
flash would have been activated by the next `play-start`, and both workspaces would then have refused to open. Now:

- `play-start` refuses a bundle of another Incus version than the saved data **before** it changes anything, and names the command below.
- `polyseatctl runtime-upgrade --approve` (root, owner builds) changes the runtime and both records together.
- `polyseatctl runtime-revert --approve` is the way back.

Versions are what the binaries call themselves: the release `v7.7.0` is `7.7`. Only pairs listed in the controller's
`INCUS_UPGRADES` are taken (now `7.5.1:7.7`); a pair is added after its database patches have been read.

**Upgrade on Tower**, in this order:

1. Install the plugin package with this controller and the daemon bundle that supports the new Incus (Incus 7.7 needs Polyseat 0.53.2
   or later, otherwise NVIDIA seats come up without a GPU). A running workloads daemon does not block this.
2. Copy the new runtime triple (`<sha>.tar.gz`, `.manifest.json`, `.manifest.json.sig`) to `bundles/` on the flash.
3. Stop everything: `play-stop`, then `workloads-stop`. **This takes every container of the workloads Incus down**, so the next
   steps must not be typed in one of them.
4. `polyseatctl runtime-upgrade --approve`
5. `polyseatctl workloads-start`, then look at the containers. Only then start a play session.

| Step of `runtime-upgrade` | If it fails |
|---|---|
| Nothing runs, both workspaces have a valid clean-stop record, the version pair is reviewed, the bundle verifies | refused, nothing changed |
| Copy of `incus/database`, the record and the clean-stop record to `before-incus-<version>.<time>.<pid>/` in each workspace, compared by content | refused, nothing changed |
| `activate` (its binaries must run here; the old bundle stays as the previous one) | the old runtime stays |
| The records get the new version, the old one and the name of the backup | run the command again, it finishes |

`runtime-revert` puts the copied databases, records and clean-stop records back and rolls the runtime back. It refuses when an
instance or a custom volume was added or removed since the upgrade, because the old database does not know about that. The newer
database is kept as `reverted-database.<time>.<pid>`, and the newer bundle is removed from the flash. Settings changed in Incus since
the upgrade are lost; what is inside the containers is not touched by either command. The backups are never deleted by the
controller: remove them by hand once the new version has proved itself.

## Next to the workloads daemon

The workloads daemon ([workloads.md](workloads.md)) runs for as long as the array does, so every check that used to read "nothing of
Polyseat is left" is about the **play instance** only: its `INCUS_DIR` (`/mnt/cache/polyseat/incus`), its LXC state
(`/var/lib/polyseat-lxc`), its cgroups `polyseat-unraid-canary` and `-watchdog`, the payload groups below the first, its pid and
status files in `$RUN_DIR`. The workloads daemon has the same shapes under other names (`polyseat-unraid-workloads`,
`/mnt/cache/polyseat/workloads/...`, `/var/lib/polyseat-lxc-workloads`, `workloads-*` files) and is skipped by exact group, never by a
substring.

| Check | Scope |
|---|---|
| `play-recover`: no `incusd`/`polyseatd`, no process in a seat or plugin cgroup | A process whose cgroup is `polyseat-unraid-workloads` or below it is ignored (its `incusd`, `lxc.monitor.*`, `lxc.payload.*` of the owner's containers); a lookalike name is not. An `incusd` anywhere else, a seat payload anywhere else, and anything in the play groups still refuse |
| `play-recover`: runtime-binary leak check | Shared `canary_leak_check`: skips the other daemon's group; an operator's `incus` client on the workloads workspace is skipped; any other process of the runtime outside both groups is a leak |
| `play-recover`: cgroups, mounts | Only `polyseat-unraid-canary(-watchdog)` and mounts at or below `/mnt/cache/polyseat/incus` |
| `play_recovery_reason`, `play_state` | Play's records only (`.reason`, `play-host.json`, `polyseatd-status.json`, `persist.json`/`clean-stop.json` of the play workspace); the workloads daemon holds its own lock, not the controller lock, so it never turns the state to `busy` (only a start after a reboot waits briefly for the controller lock to rebuild the runtime slot) |
| `play-start`: refusals | Play's `incusd.pid`, `polyseatd.pid`, cgroups, `.reason`, records. One more, new: if the runtime bundle on the flash is not the active one and the workloads daemon runs (it executes from the active slot), the start is refused with *"stop the workloads daemon first"* before anything is written |
| Memory floor | Play cgroup and play stop files only (see above) |
| Seat priority (`renice -12`) and CPU pinning (`taskset`) | `play_payload_seat`: the cgroup must be `<play group>/.../lxc.payload.<seat>`; payload groups of the workloads daemon (same shape, other parent) are never touched, even for a container named like a seat |
| `activate`, `rollback`, `recover`, `uninstall` | Refuse while the workloads daemon runs or is in transition (it executes from the runtime slot); unchanged |
| The legacy `stop` / the emergency stop | Removes the play groups only; `workloads-*` is stopped by `workloads-stop` |

The other way round, `workloads-recover` and the workloads leak check skip the play groups and the play `INCUS_DIR`.

## The legacy stop

`polyseatctl stop` is what the old service Stop button and any older caller invoke. It used to be the emergency stop: hard
cgroup kill of the play groups, no Incus clean-stop record, and with it a *Wiederherstellung nötig* afterwards. In an owner build
it now does, in this order: (1) if a session or controller operation holds the lock, `play-stop --wait 300` (the same graceful end
as the Stop button: polyseatd, the seats in upstream's order, the Incus clean stop, the host restore); (2) only then the
emergency path (`canary-emergency-stop`, `svc_stop full`), which after a graceful end finds nothing to kill. If the session does
not end in 300 s the emergency path follows and the log says so. `stop --emergency` skips (1) and is what `event/stopping_svcs`
uses after its own bounded `play-stop`. Signed builds are unchanged. The workloads daemon is not part of any of this.

## The WebUI (Incus tab)

The page is the **Incus** tab of the main menu (`Incus.page`, `Menu="Tasks:75"`, `Type="xmenu"`: after VMs and before Apps), because the
owner's dev box is an Incus container and so does not appear under VMs. Tools → Polyseat is a small page that links to it; Settings →
Polyseat stays where it was. The page is one tabbed surface; the selected tab is kept in the URL hash (`/Incus#seats`; the old `#sessions` still opens Seats):

1. **Overview**: a responsive card grid. The **Play session card** (state `running`, `idle`, `busy` or `needs-recovery` from
   `play-status`, address as a link, running seat count, time left, how the last session ended; **Start**, **Stop**, **Wiederherstellen**
   (only when recovery is needed) and **Manage seats & pairing** (only while it is up)); the **Workloads card** (state, the
   container count, `WORKLOADS_MEMORY_MB` / `WORKLOADS_CPUS` limits, **Start** or **Stop all**); the **GPU card**
   (read-only: the kernel driver bound to `0000:01:00.0` read from sysfs, and the hold files in `/var/run/gpu-holds` such as
   `polyseat-play` or `vm-<name>`; API action `gpu`, no Docker calls). Help is behind
   a small "?". Below them the instances table (see below).
2. **Seats**: polyseatd's own web interface, embedded in an iframe through the same-origin proxy (next section), with a slim bar for
   the play state and Start/Stop. While no session runs it shows an empty state with Start; the frame loads on first use during a session and stays loaded until the session ends.
3. **Containers**: the workload containers with per-container Start/Stop and the workloads daemon's controls.
4. **Runtime & updates**: Service, Resources, Isolation and the runtime bundles. 5. **Logs & diagnostics**.

Tools -> Polyseat is a small page that links to the Incus tab; Settings -> Polyseat stays where it was. The Dashboard tile also links to
the Seats tab. Details of the Overview's instances table and the other behaviour:

- the **Instances table**, one row per play seat (`seat1`, `seat2`, ... from the play status) and per workload container (from the
  workloads status): name, type (Seat / Container), daemon (Play / Workloads), status, IPv4, CPU %, RAM (used / limit) and autostart.
  It is filled from one read-only call (`incus-overview`, see [workloads.md](workloads.md)); CPU and RAM come from the cgroup files,
  so a value that cannot be read shows `-`. Seats have no buttons (polyseatd manages them; their addresses are not known to the
  controller and show `-`). Expand an IPv4 address to see the others. Addresses in the server's IPv4 /24 come first.
  A container row has **Start** when stopped and **Stop** when running. Both need the workloads daemon in state `running` and an owner build, go through the same
  same-origin POST, CSRF token and open gate as every action (API actions `workload_start`, `workload_stop`, argument = the name,
  validated against the instance-name pattern; the server compares the confirmation with the name), and are refused by the controller
  when the container is not listed or, for a start, when the policy is violated. A confirmed button stays off and reads *Starting…* /
  *Stopping…* until the container's status changes (at most 200 s);
- Stop dialogs name the target. **Cancel** or Escape leaves it running. **Stop** or **Stop all** sends the action-specific
  confirmation to the API. Recovery, restart and runtime changes still require typing the displayed phrase.
- the legacy Service, Resources and Isolation cards (now on Runtime & updates).

- In an owner build the service Start/Restart/Stop buttons are hidden (a note says where the controls are) and the gate pill says
  **Owner mode**. Other builds are unchanged.
- **Start** and **Stop** of the play session go off as soon as the action is confirmed and read *Starting…* / *Stopping…* until the
  play state changes (Start: leaves `idle`; Stop: leaves `running`), or the request is refused, or 3 / 6 minutes have passed.
- **Extend** stands above them on the play card while a session runs: **+30 min**, **+1 h**, **+2 h** (API action
  `play_extend`, argument `minutes`, one of 30, 60 and 120). It goes off without a dialog and then says when the session
  ends now.
- The **Phone board card** follows the Workloads card on the Overview: state, address, version, **Turn on** and **Turn
  off** (with a dialog, without a phrase to type). The address is a link only if it reads exactly
  `https://<host>:<port>/`. If something about a board that is on is not right, the card says what, and **Turn on
  again** repairs it. A build without a board has no card. The page asks for it (API action `board`) apart from
  everything else, so that a slow board holds up no other card.
- **Connect a device** on that card opens a dialog with a QR code for the phone's camera, the same as an address and a
  code to type, the time that is left, and a link that opens and connects the browser the page is open in. As soon as a
  device has used the code, the dialog says which. After **Turn on** it opens by itself if no device is connected yet.
  Below the address the card lists the **Connected devices**: name, when each was last seen, whether it gets
  notifications or is the Windows helper, and **Remove**, which asks first. The API actions are `board_invite` and
  `board_disconnect` (`id`). The code is in that one answer and in the open dialog, nowhere else.
- Isolation says what an owner build does: polyseatd on the LAN at `:47800` only while a session runs, the phone board, if it is
  turned on, on one port of the LAN address for connected devices only, seats and workload containers bridged onto `br0`, the
  NVIDIA RTX by device access under the GPU admission guard (a VM that owns it wins), data in
  `/mnt/cache/polyseat` (seats, Incus), the game library (`LIBRARY_PATH`) and `/mnt/cache/polyseat/workloads`. The "Data directory: not
  configured" meter belongs to the old bounded canary; where it has no value the page lists the real directories instead
  (`metrics.persistent`: name, path, filesystem, size, free).
- Settings → top: *Open Incus (main menu)*. The Dashboard **Incus tile** is read-only: the play state, the workloads state and one line
  per instance (status dot, name, address, memory in use), filled in by the browser from the same overview and refreshed every 15 s;
  its header links to the Incus tab.

In owner mode, seat1 also permits the read-only device `tower-downloads` from `/mnt/user/Downloads` at `/home/player/TOWER`.

### The polyseatd proxy (`include/polyseatd.php`)

polyseatd's interface (static `/`, `/app.js`, `/style.css`, and `/api/...` with a server-sent `/api/events`) is not re-implemented:
`/plugins/polyseat-unraid/include/polyseatd.php?p=<path>` fetches it server-side and serves it from Unraid's own origin.

- **Allowed**: `p` is `/`, `/app.js`, `/style.css` or starts with `/api/`; no `..`, `//`, `:`, `%2e`, `%5c`, control characters or
  `#`, at most 2048 bytes. Methods GET, HEAD, POST, PUT, PATCH, DELETE.
- The embedded view uses the normal Polyseat login. Only the daemon-issued session cookie is relayed under a separate name scoped to the proxy path (Secure, HttpOnly, SameSite=Strict).
- Every write requires the Unraid CSRF token. Cross-site requests are refused. A separate plugin header preserves the check after Unraid validates and consumes its POST header.
- **TLS**: the daemon's self-signed certificate is verified against `<state_dir>/tls/cert.pem` (its SAN holds the LAN address);
  verification is never disabled.
- **Index rewrite**: `/` is served with the two absolute references pointed at the proxy and a small script in front of `app.js` that
  routes API calls, file uploads and the event stream through the proxy. The daemon joins 16 MiB browser requests into the original file or 1 GiB piece on its state disk. Up to four partial uploads are held, each reclaimed after two idle minutes or on daemon exit. Files up to 1 GiB can go to stopped seats.
- **Streaming**: `/api/events` is relayed chunk by chunk (`X-Accel-Buffering: no`, no output buffering) until either side closes or 30
  minutes pass (the browser reconnects by itself).
- **No session**: 503 with "Polyseat is not running - start a play session" (HTML for pages, JSON for `/api/`).
- Seat files are streamed as raw multipart data through PUT and forwarded as POST so repeated files and relative paths survive PHP form parsing.

## Approval in each mode

| | signed (default) | owner |
|---|---|---|
| Approval | Ed25519 token from another machine, `canary-approval.json` + `.sig` on flash, ≤ 30 min (6 h for polyseatd-play) | `owner-approval.json` written by `play-start` in the RAM run directory, ≤ 24 h |
| Checks | signature + revocation list, host, bundle/seat image by hash, action, expiry | the same without a signature: file private to root, host, bundle/seat image/daemon by hash, exact action set, expiry |
| Other signed tokens | needed | not consulted |
| `config-set` / `config-reset` | token action | no token (an admin's click); the canary whitelist of settings still applies |
| `start` / `restart` (service) | token | no action covers them: refused. A session is started with `play-start` only |
| `play-start` | refused | root only |
| `play-stop`, `play-status` (aliases of `polyseatd-stop`, `polyseatd-status`) | token-free | token-free |
| `play-recover` | refused | root only |
| `workloads-instance-start NAME`, `workloads-instance-stop NAME`, `incus-overview` | refused | root only, token-free (see [workloads.md](workloads.md)) |
| `play-extend MINUTES` | refused | root only, token-free |
| `board-on [PORT]`, `board-off`, `board-start`, `board-stop`, `board-status`, `board-invite`, `board-disconnect ID` | refused | root only, token-free |
| `stop` (legacy) | emergency stop | graceful `play-stop --wait 300` first, then the emergency path (`stop --emergency`: the emergency path alone) |

## Files on the flash (`/boot/config/plugins/polyseat-unraid/`)

| File | Content |
|---|---|
| `polyseat-unraid.cfg` | settings (never removed) |
| `allowed_signers` | the release key; bundle, seat image and daemon signatures are verified against it |
| `bundles/<sha256>.tar.gz`, `.manifest.json`, `.manifest.json.sig` | runtime bundle(s) (existing layout) |
| `seat/polyseat-desktop.tar.xz`, `seat/seat.manifest.json`, `seat/seat.manifest.json.sig` | the signed seat image (namespace `polyseat-unraid-seat-image`) |
| `daemon/polyseat-daemon.tar` (+ `daemon/polyseat-daemon.tar.sig` unless the controller pins its hash) | the polyseatd bundle |
| `state/pointer.json`, `state/journal.json` | active bundle and transaction journal (existing) |
| `assign.json` | the owner's list of the keyboards, mice and controllers at the server that a seat gets (never removed), see *Keyboards, mice and controllers at the server* |
| `board/enabled` | the phone board is turned on, and its port: `{"schema":1,"port":8443}`. Its existence is the switch; `board-off` removes it |
| `board/board.json`, `board/adb/*.pem` | the phone board's own settings and its keys for Android TV (never removed). They hold secrets, see [security-analysis.md](security-analysis.md) |

In RAM (gone at reboot): the runtime slots, `/var/lib/polyseat-unraid-seat-image`, `/var/lib/polyseat-unraid-daemon`,
`/var/run/polyseat-unraid/*` (approval, lock, status, evidence, the phone board's socket and pid file). Persistent state
lives on `cache/polyseat` as before (Incus, polyseatd credentials, Steam) and in the game library dataset.

## What is restored after a session

Unchanged from operation 8, now also for the two new host changes: `kernel.sysrq`, the tty1 keyboard, the udev rule, the
device-owner helper and the uhid module, the Incus clean-stop record and the cgroup. New in `play-host.json`:
`energy_performance_preference` of every CPU if `PLAY_CPU_PERFORMANCE=yes` (recorded, set to `performance` for the
session and written back value by value; an unreadable file or an odd value refuses the start before anything is
changed; a host without the files is skipped; a failed restore keeps `play-host.json`, so the next start refuses).
Also new there: the CPU package's long-term power limit if `PLAY_CPU_POWER_LIMIT_WATTS` is above 0 (owner GO 2026-12-14). The
controller reads Intel RAPL `intel-rapl:0` (`package-0`, constraint 0 `long_term` = PL1, constraint 1 `short_term` = PL2),
records PL1 as `pl1: {"uw": "..."}` and raises it to the setting for the session; on the stop, the failure path and
**Wiederherstellen** the recorded value is written back. Only a raise is made: a setting at or below the current PL1, or a
host without the zone, records `{}` and changes nothing. A setting above PL2, an odd zone (other name or constraint, a
link, a value that is not a number) refuses the start before anything is changed. PL2 and the time windows are never
written, and a reboot restores the firmware's PL1 anyway. Tower: `PLAY_CPU_POWER_LIMIT_WATTS="253"` (i7-14700K, firmware
125/253 W): under GTA VI the P-cores held 3.9 GHz at 125 W and 5.3-5.5 GHz at 253 W, at 73-84 °C package.
`PLAY_SEAT_CPUS` (`0-15` for all seats, or `seat1=0-7;seat2=8-15`; a seat not named is not pinned) is checked against
the CPUs the play cgroup may use (`0-27` on Tower) when saved and when a session starts; every ten seconds the loop gives
every thread of every process in a seat's `lxc.payload.<seat>` cgroup that list with `taskset` (idempotent; nothing
outside a seat payload cgroup is touched; affinity ends with the process, so there is nothing to restore).

## The permanent Incus for the owner's own containers

Separate from play, started with `workloads-start` (WebUI Workloads card) or at array start if `WORKLOADS_ENABLED=yes`, stopped
cleanly before the array stops, never a play session: see [workloads.md](workloads.md). A play session and the workloads daemon
run side by side (own `INCUS_DIR`, cgroup, lock, LXC state); `activate`, `rollback`, `recover` and `uninstall` refuse while the
workloads daemon runs, because the runtime slot is its binary. Which play-side checks that scoped, and how, is the section *Next to
the workloads daemon* above.

## The phone board

An info board and remote control for the owner's phone: one small service with a web app in it that is always there and
can therefore also start a session. [board.md](board.md) says what it is, [security-analysis.md](security-analysis.md)
what it means for the host. This section is about how the controller runs it.

| Verb | Does |
|---|---|
| `board-on [PORT]` | Turns it on: remembers that on the flash, starts the service, waits until its address is open, and prints it. Once more, it repairs what is missing, or moves the board to the port that is named. If the address does not open within 15 s, everything is taken back and the last line says why. |
| `board-off` | Turns it off: ends the service. Its settings and the connected devices stay. |
| `board-start` | For the boot and for a plugin update. If the board is turned on, it starts the service, or replaces one from an earlier package. Otherwise it does nothing. An address that is not open yet is a warning and no failure, because the service keeps trying by itself. |
| `board-stop` | Ends the service only. `board-start` or the next boot brings it back. |
| `board-status` | One JSON line: `state` (`off`, `running`, `stopped`, `missing`), `url` (null while no address is open), `pid`, `rss_kb`, `version`, `port` (set while the board is turned on), `trusted` (false if there is only a self-signed certificate), `note`, one sentence about what is wrong, if anything is, and `devices` with `id`, `name`, `added`, `seen`, `helper` and `notify` for each connected device. |
| `board-invite` | A new code that connects one device, as one JSON line: `url` with the code in it, `short` (the address for somebody who types), `code`, `until`, and `qr`, the QR code as an SVG path. Whoever reads that line gets in, so it is in no log. |
| `board-disconnect ID` | Takes its access from the device with that ID in `board-status`. It needs a new code to get in again. |
| `logs board [N]` | The last lines of its log. |

- **While somebody plays** all of this works: no verb waits for the controller lock. Those that start or end the service
  share a lock of their own (`board.lock`). The switch is a file and not a setting, because `config-set` needs the
  controller lock.
- **The port** is 8443, or the next free one up to 8452. `board-on PORT` takes another one from 1024 to 65535. A port on
  which another program listens is refused and never taken over.
- **The address** is this server's in the LAN, with the certificate that Unraid has for it (Settings, *Management
  Access*): `https://192-168-1-10.<hash>.myunraid.net:8443/`, or `https://192.168.1.10:8443/` as long as there is only a
  self-signed one, about which browsers warn. The service follows when Unraid changes the address or the certificate.
- **A device is connected to one address.** With another port, another IP address of the server, or the proper
  certificate in place of the self-signed one, the address is a new one, and each device has to be connected again. So
  give the server a fixed IP address and get the proper certificate first.
- **If the name is not found** in the LAN although Unraid shows it, the router keeps private addresses out of DNS answers
  (DNS rebind protection). It then needs an exception for `myunraid.net`, as it does for Unraid's own pages.
- **The service** runs in place from the package (`bin/polyseat-board`), since `/run` is mounted noexec and a copy would
  cost its size in RAM once more. Before every start its SHA-256 is compared with the one pinned in the controller. It
  is the leader of a session of its own, with nice 5 and a clean environment, outside the cgroups of both daemons. Its
  supervisor starts it again when it fails.
- **Reboot:** `boot` starts it, detached, if it is turned on, also if the network is not up yet. It opens its address as
  soon as there is one.
- **Array stop:** it keeps running. What it needs is on the flash and in RAM.
- **Uninstall:** see the table at the top. An uninstall that is refused, for example because the workloads daemon runs,
  leaves the board alone.

## Updating the installed owner build on Tower

The installed `.plg` is the template: build the package (`POLYSEAT_APPROVAL_MODE=owner build-plugin-package.sh VERSION OUT
canary`), copy it to `/boot/config/plugins/polyseat-unraid/pkg/`, and give the installed plugin file a new `version`,
`pkg` entity, package `FILE` name and SHA256; every other `FILE` stays byte-identical. Install it while play is `idle`
(the pre-flight refuses otherwise) **under the file name `polyseat-unraid.plg`**: Unraid's `plugin install` registers a
plugin by its file name, so a file called `polyseat-unraid-2026.12.14.1.plg` becomes a second plugin next to
`polyseat-unraid.plg`, and the next boot installs both in name order, the old one last (Tower 2026-12-14: fixed by hand,
never with `plugin remove`, whose remove method uninstalls the runtime). Check afterwards that `/boot/config/plugins/` and
`/var/log/plugins/` hold exactly one `polyseat-unraid.plg` and that `plugin version` prints the new version.

**With the phone board** the package needs one more input and the installed `.plg` one more line:

1. `sh unraid/scripts/build-board.sh OUT` (an existing directory, not on Unraid) builds the program with the pinned Rust
   toolchain. It writes `polyseat-board`, its version, the licence texts of everything that is linked into it, and
   `SHA256SUMS`. The same source gives the same bytes in any directory, as long as the C compiler is the same too
   (`ring` has a few files in C).
2. `POLYSEAT_BOARD=OUT/polyseat-board`, next to `POLYSEAT_APPROVAL_MODE=owner`, has `build-plugin-package.sh` put it
   into the package and pin its hash and version in the controller. Without it the package has no board: `board-status`
   says `missing`, and the card hides itself unless the board was turned on before.
   `POLYSEAT_HELPER=FILE.apk` puts the helper for Android tablets next to it
   ([helper/android/README.md](../board/helper/android/README.md) builds and signs it). Without it the board says that it
   does not have one. Take the APK that is installed on the tablets, or a newer one with the same key: Android refuses an
   update that was signed with another.
3. The last script of the installed `.plg` must call `"$CTL" board-start` after the package is in place, as the one in
   the repo's template does. That is what replaces the running board of the version before. Without the call the old one
   runs on until the next boot; the card says so and offers **Turn on again**.

**How the updates with the board went in** (2026-12-24, from `2026.12.24.1` on), worth keeping to:

1. Build from a committed state whose CI is green, and compare the package with the one that is installed, file by file:
   only what the commits changed may differ. The program CI built has the same SHA-256 (`phone-board` prints it).
2. Copy the package, the new `.plg` and their checksums into a directory of their own on a pool, not only into RAM. Nothing
   answers at the plugin's download address, so every file the `.plg` names has to lie on the flash with the right content
   before the plugin manager reads it.
3. Look before touching anything: play is `idle`, the checksums are right, exactly one version is installed, and its own
   files are complete. Then put the installed package, its `.plg` and the settings aside, in the same directory.
4. Put the new package into `pkg/` by a rename, and run `plugin install <dir>/polyseat-unraid.plg forced`.
5. Check the version, the program's SHA-256, `board-status` and the board's log, and that the workloads daemon still has
   its pid. A phone that has the board open loads the new app by itself.

**The way back** is the same with what was put aside: its package into `pkg/`, `plugin install` with its `.plg`. If that
version has no board, `board-off` comes first.

## What the owner has allowed on Tower

All of this needed a GO of its own and is in use: the installed plugin, `PLAY_CPU_PERFORMANCE`, the raised power limit and
CPU pinning, sessions of more than 6 hours (`PLAY_SESSION_HOURS`), the workloads daemon with the owner's container and a
larger quota of `cache/polyseat` (all in November and December 2026), and the phone board's port in the LAN (2026-12-24).

Anything else still needs one. The rules for the GPU, the VMs and br0 stay as in [gpu-path.md](gpu-path.md) and
[steam.md](steam.md).
