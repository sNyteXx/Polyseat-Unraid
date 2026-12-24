# Workloads: a permanent Incus on Tower for the owner's own containers

Owner decision 2026-11-01: the owner's dev/services VM ("UbuntuServer" = UbuntuDev: about 30 docker containers and a
Tailscale subnet router) moves into an Incus **system container** on Tower. That needs an Incus daemon that lives as long as
the array does. Play sessions keep their own, session-scoped daemon exactly as before ([plugin-owner-mode.md](plugin-owner-mode.md)).

Owner-mode builds only (`POLYSEAT_APPROVAL_MODE="owner"`, canary gate). A signed build refuses every `workloads-*` verb, and
nothing here changes its behaviour. The migration itself (rsync of the VM into the container, cutover, rollback) is the
operator's, following `ubuntudev-migration/PLAN.md`; the controller only runs the daemon and keeps it inside a policy.

## How it differs from play

| | play session | workloads |
|---|---|---|
| Started by | `play-start` (WebUI Start); **never** at boot | `workloads-start`; at array start only if `WORKLOADS_ENABLED=yes` |
| Lives | until `PLAY_SESSION_HOURS` are over or Stop | until Stop or array stop |
| Incus state | `/mnt/cache/polyseat/incus` (pool `default`) | `/mnt/cache/polyseat/workloads/incus` (pool `workloads`, `dir` driver) |
| cgroup | `polyseat-unraid-canary` (+ watchdog group, memory floor, `memory.oom.group`, `cgroup.kill` on expiry); no controllers below the daemon | `polyseat-unraid-workloads`: a cpuset and an optional memory cap, every controller delegated to the containers (below). No oom group, swap/pids limit, watchdog, expiry or memory floor |
| Lock | the controller lock, held for the whole session | `$RUN_DIR/workloads.lock`, held by its supervisor; never waits behind a session |
| Instances | upstream's seats (policy: `play_seat_guard`) | only `WORKLOADS_INSTANCES`, in the shape below |
| Daemon env | deny-tools (`modprobe zfs ...` stubs, read-only `nft`), PATH starts with them | the same stubs, in a directory of its own |

Same signed runtime slot (`/usr/local/polyseat-unraid/current`), same `canary_launch` (private mount/pid/cgroup namespaces, the
tmpfs `switch_root` that lets LXC pivot on Unraid's rootfs). Two daemons run side by side in different mount namespaces.

## Files and paths (what is per instance, what is shared)

| | play | workloads |
|---|---|---|
| `INCUS_DIR` | `/mnt/cache/polyseat/incus/incus` | `/mnt/cache/polyseat/workloads/incus` |
| record / clean stop | `.../incus/persist.json`, `clean-stop.json` | `.../workloads/workloads.json`, `clean-stop.json` (`.used.json` after it is consumed) |
| cgroup | `/sys/fs/cgroup/polyseat-unraid-canary`, `-watchdog` | `/sys/fs/cgroup/polyseat-unraid-workloads` (+ `init.scope`, `lxc.monitor.NAME`, `lxc.payload.NAME`) |
| pid file | `$RUN_DIR/incusd.pid` | `$RUN_DIR/workloads-incusd.pid` |
| client config (`INCUS_CONF`) | `$RUN_DIR/client` | `$RUN_DIR/workloads-client` |
| daemon log | `/var/log/polyseat-unraid/incusd.log`, `.out` | `workloads-incusd.log`, `.out` (copy-truncated at 8 MiB: `/var/log` is a 128 MiB tmpfs) |
| LXC state | `/var/lib/polyseat-lxc/{root,hooks,deny-tools,hook-log}` | `/var/lib/polyseat-lxc-workloads/{root,hooks,deny-tools}` |
| lock / stop / status | controller lock, `polyseatd-stop`, `polyseatd-status.json` | `workloads.lock`, `workloads-stop`, `workloads-status.json` |
| **shared** | the runtime slot and its binaries; `/etc/subuid`; `/var/lib/polyseat-lxc/rootfs`, liblxc's compiled-in mount point (an empty directory each daemon uses inside its own mount namespace). A play stop used to remove it: it no longer does while `$RUN_DIR/workloads.claim` exists (taken under `lxc-shared.lock`) |

`$RUN_DIR` is `/var/run/polyseat-unraid`. The workspace is inside `cache/polyseat`, which the Fix Common Problems "New
Permissions" job already skips, and which `persist_mount_check` requires to be mounted with a quota and 8 GiB free. The
quota was raised from 150 to 350 GB for this on 2026-11-02 and is 520 GB since 2026-12-23. Snapshots count in it, see
[plugin-owner-mode.md](plugin-owner-mode.md), *The seats' storage: quota and snapshots*.

Coexistence is enforced where it could bite (the play side's own list of scoped checks is in [plugin-owner-mode.md](plugin-owner-mode.md), *Next to the workloads daemon*): the shared leak check skips the other daemon's cgroup (and an operator's `incus`
client); the shared teardown is pointed at the workloads group only (it used to remove a watchdog group by name); `activate`,
`rollback`, `recover` and `uninstall` refuse while the workloads daemon runs or is in transition, because they replace or remove
the runtime slot it executes from (they take the workloads lock for the rest of the operation).

## Lifecycle

`polyseatctl workloads-start | workloads-stop [--wait SECONDS] | workloads-status` (root, owner mode, no token), and
`workloads-recover --approve` on the console. The **Workloads** card on the **Incus** tab shows status and offers **Start** or
**Stop all**. Confirming **Stop all** shuts down every workload container and the daemon. Settings are in the **Workloads** tab of Settings.

**One container** (`workloads-instance-start NAME`, `workloads-instance-stop NAME`; root, owner mode, no token; the **Start** and
**Stop** buttons of a container's row in the Incus table): `NAME` must match the instance-name pattern and be listed in
`WORKLOADS_INSTANCES`, and the daemon must report state `running` (not `starting`, `stopping`, `degraded` or `failed`), else the
controller refuses before it touches Incus. A start is also refused while `wl_policy_check` reports a violation of that instance or a
global one (or cannot evaluate the policy); a stop is not (stopping is always allowed). Start is `incus start NAME` (limit 60 s), stop
is `incus stop NAME --timeout 120` (limit 150 s, the same clean stop the daemon's own stop sequence uses; it never forces). Both are
logged to the controller log. The WebUI names the container in the confirmation dialog for both actions. Play seats
have no such verb: polyseatd starts and stops them.

`incus-overview` (read-only, root, owner mode, no token) prints the one JSON object the Incus table and the Dashboard tile show: the play
state and seats, the workloads state, `WORKLOADS_MEMORY_MB` / `WORKLOADS_CPUS` and the containers, each with status, IPv4 addresses,
`cpu_pct`, `mem_bytes` and `mem_max`. It never asks Incus: the lists come from the files the two supervisors keep
(`polyseatd-status.json`, `workloads-status.json`). CPU and memory are read from the cgroup of each instance, which must be a real
directory (symlinks are not followed): workload containers at `/sys/fs/cgroup/polyseat-unraid-workloads/lxc.payload.NAME` (or, in the
current layout, `.../polyseat-unraid-workloads/daemon/lxc.payload.NAME`), seats at
`/sys/fs/cgroup/polyseat-unraid-canary/daemon/lxc.payload.NAME`. `cpu_pct` is the growth of `usage_usec` in `cpu.stat` over 0.5 s as a
percentage of one CPU, `mem_bytes` is `memory.current`, `mem_max` is `memory.max` (`max` = no limit = `null`); anything that cannot
be read is `null` (a group without the memory controller has no `memory.current`).

**Start** (`workloads-start`, returns once the supervisor is launched; `--boot` also waits up to 2 minutes for the pool and
up to 10 minutes for the cgroup root to delegate `cpu cpuset memory pids`, which Unraid does only some time after array start;
on Tower 2026-11-04 the boot start failed three times on exactly that. The controller never enables a root controller itself):
1. Takes the workloads lock, refuses over a daemon or cgroup of an earlier run (`workloads-stop` clears them).
2. The active runtime must verify on the flash (one is activated once by `play-start`, or by `activate`). After a reboot its RAM slot is rebuilt from the flash, as `boot` does for
   other builds, under the controller lock (waits up to 60 s for it; a play session has the slot already and is not waited for).
3. Prechecks without any change: tools, LSM gate, `WORKLOADS_*` settings, bridge `br0`, cgroup v2 with `cpu cpuset memory pids`
   delegated, the dataset (mounted, quota, space), the workspace record (below).
4. A detached **supervisor** (`workloads-run`, holds the lock) repeats them and then: claims the shared LXC mount point,
   prepares its LXC directory and deny-tools, **loads the kernel modules**, ensures the subuid block, **consumes the clean-stop
   record**, makes the cgroup (cpuset from `WORKLOADS_CPUS`, `memory.max` from `WORKLOADS_MEMORY_MB`, read back), launches incusd,
   moves it into its leaf and delegates the controllers (see *cgroup layout*),
   waits for health (socket `0600`, `info`, no network listener, daemon inside its group), bootstraps a fresh workspace
   (`storage create workloads dir`, root disk in the default profile), and runs the policy once.
5. Instances with `boot.autostart=true` are started by Incus itself. The controller starts a container only on the owner's click
   (`workloads-instance-start`, above); it never deletes or execs into one.

**Running**: every 2 s the daemon must be alive and a stop request seen; every 10 s the policy runs, the card's view
(`workloads-status.json`: state, instances with state and IPv4) is rewritten and the logs are size-capped.

**Stop** (`workloads-stop`; from the WebUI, or `--wait 600` from `event/stopping_svcs`, alongside the play stop): for each
instance `incus stop --timeout 120` (forced after that, which makes the stop unclean), the policy once more, `incus admin shutdown
--timeout 60`, wait for the daemon to exit **by itself**, then the group is removed (the kill is the last resort and the only
use of `cgroup.kill`). Only if all of it was clean is `clean-stop.json` written (root 0600; instances stopped, `autostart` kept,
because a permanent container starts again next time). Everything is logged to the controller log. The array stop waits for it.

**Clean-stop record and recovery**: a workspace is reopened only with the record of a clean stop of the same Incus version (another
version: `runtime-upgrade`, see [plugin-owner-mode.md](plugin-owner-mode.md), *Another Incus version*). The
record is consumed *before* the daemon starts, so a crash or failed start from there on means the next start refuses ("recorded
no clean stop"). `workloads-recover --approve` (which ignores a running play session: its group, its processes and its `INCUS_DIR` are not this daemon's) writes a record `{recovered: true}` after checking, as play's rules do, that nothing
of the last run is left: no daemon, no cgroup, no process in the group or with `INCUS_DIR` set to the workspace, nothing mounted
below it. It cannot run while the lock is held. After a power loss or crash there is no clean-stop record either, so the dev box stays down until
the owner has looked and run `workloads-recover --approve`: that is the price of never opening a workspace the controller cannot vouch for. A supervisor that died with the daemon still up leaves the card at
"Daemon without supervisor"; `workloads-stop` then runs the same stop sequence in a new supervisor (and kills what is left of a
dead daemon's containers, on purpose).

**Boot**: `event/disks_mounted` runs `polyseatctl boot`; in owner mode it verifies the bundle and, only if `WORKLOADS_ENABLED=yes`,
launches `workloads-start --boot` detached. A play session is never started there.

## Plugin upgrades

The `.plg`'s pre-flight refuses an upgrade while a **play session** runs (`play-status` `running` or `busy`), not while this daemon
runs. That is safe because the supervisor does not execute the installed files: `workloads-start` (and the adopt run of
`workloads-stop`) copy `polyseatctl` and `schema.json` to `$RUN_DIR/workloads-ctl/` (RAM, root 0700/0600, compared byte for byte, a
symlinked directory refused) and start `/bin/bash` on the copy (`/run` is noexec); the copy is removed when the supervisor ends and by
`uninstall`. `upgradepkg` replaces the files on the RAM root; the running bash keeps parsing its own copy, and the settings it
validates come from its own `schema.json`. The new release is what the next start copies. A new `workloads-stop` talks to an older
supervisor through the files named in the files table above (stop request, status, lock), so those names and meanings must stay
stable across releases; a release that changes them must say "stop the workloads daemon first" in its notes. Containers are
Incus's and are not restarted by an upgrade.

A new **runtime bundle** is another matter: daemon and containers run from the slot it replaces, so `runtime-upgrade` and
`runtime-revert` need this daemon stopped and refuse while it runs, starts or stops.

## cgroup layout

Since release 2026.11.02.4 the group is laid out as systemd lays out a delegated unit, so that every container has its own
`cpu cpuset memory pids` (and `io hugetlb`): Incus applies an instance's `limits.*`, systemd inside counts memory (`MemoryCurrent`),
docker inside accepts `--cpus`, `--memory`, `--pids-limit`.

```
/sys/fs/cgroup/polyseat-unraid-workloads   cpuset.cpus = WORKLOADS_CPUS, memory.max = WORKLOADS_MEMORY_MB (the cap of everything)
  │                                        subtree_control = every controller the group has; the root of the daemon's cgroup namespace
  ├─ init.scope                            unshare + incusd (and its forks): a leaf
  ├─ lxc.monitor.NAME                      LXC's monitor of a container
  └─ lxc.payload.NAME                      the container; LXC delegates the controllers further down to its systemd
```

How it comes about (`canary_launch` operation 9, `wl_cgroup_delegate`): the launcher writes itself into the group (not a leaf) and
unshares its cgroup namespace there, so the group becomes the namespace root. Its first process (later incusd) waits. The supervisor
then moves both launcher processes (`unshare` and its child, checked by parent pid and `comm`) into `init.scope`, checks that the group
holds no process, and writes `+cpuset +cpu +io +memory +hugetlb +pids` (whatever the group has) into `cgroup.subtree_control`
(cgroup v2 allows that only for a group without processes). Only then does the waiting process see a delegated root and exec incusd;
otherwise it fails (`cgroup-view`) and the start fails closed. The leaf's name is not free: liblxc 6.0.6 (`cgfsng.c`, `prune_init_scope`)
puts a root-started container next to PID 1's cgroup only when that one is called `init.scope`; under any other name the containers
would nest below the daemon's leaf, where no controller can be enabled (that was the layout up to 2026.11.02.3: no controllers in the
containers). Incus reads the controllers of its namespace root (`internal/server/cgroup/init.go`). The health check requires the daemon
in `init.scope` and every controller enabled below the group.

The group-wide `WORKLOADS_MEMORY_MB`/`WORKLOADS_CPUS` stay the cap of daemon and containers together; a container's `limits.memory`
or a docker `mem_limit` can only be smaller. Stop and teardown are unchanged: the containers stop through Incus, the group is
removed depth first (`cgroup.kill` only as the last resort); `workloads-stop` of a daemon that was started by an older release
(the `daemon` leaf) removes that layout the same way. Play is unchanged: its daemon leaf keeps no controllers below it.
Unraid's `cgroup2-unraid` only removes empty top-level groups; the group always has `init.scope` from the moment it is made.

## Kernel modules

Before the daemon starts the controller loads exactly `nft_chain_nat nft_masq nft_nat nft_ct nft_compat overlay` with
`/sbin/modprobe -- MODULE`, only those not already in `/sys/module`, logs what it loaded, and **never unloads** them (they are shared
with the host). The deny-tools still stub `modprobe` for the daemon: a container's `linux.kernel_modules` works because Incus checks
`/sys/module/NAME` first and finds the module loaded; a module outside the list stays unloadable. `modprobe` pulls its own
dependencies as usual. `nf_tables` itself was already loaded on Tower (2026-11-01).

## Instance policy

Checked at start and every 10 s (`wl_policy_check`, read-only; `wl_policy_enforce` acts). One violation of an instance: it is stopped
(`--force`) and `boot.autostart=false` is pinned, and the violation is logged once. A global violation (server config, a second
project, a managed network, a pool other than `workloads` on the `dir` driver under the workspace, a default profile with
anything but the root disk) stops every instance. A start with a violating persisted instance is therefore a few seconds of that
instance running (Incus autostarts before any audit is possible); the previous clean stop only certifies a state that was in policy.

- instance name listed in `WORKLOADS_INSTANCES`; `type container`; profiles `["default"]`; not ephemeral;
- config (and the expanded config): `image.*`, `volatile.*`, `user.*`; `boot.autostart` true/false; `boot.autostart.priority|delay`,
  `boot.host_shutdown_timeout` numeric; `security.nesting`, `security.syscalls.intercept.mknod|setxattr` true/false;
  `security.privileged` only `false`; the cgroup limits `limits.cpu`, `limits.cpu.allowance`, `limits.cpu.priority`, `limits.memory`,
  `limits.memory.enforce`, `limits.processes` (safe characters; no `limits.kernel.*`, `limits.hugepages.*` or other `limits.*`); `linux.kernel_modules` only from the list above. Nothing else
  (no `raw.*`, `nvidia.*`, `security.idmap.*`, `environment.*`, `cloud-init.*`);
- devices: the root disk on pool `workloads` (the profile's, named `root`); **one** nic `nictype=bridged parent=br0` with `hwaddr`
  set and `name` `enp1s0` or `eth0`, no other nic key (so no `security.mac_filtering`, no IP); `unix-char /dev/net/tun`
  (exactly `source=path=/dev/net/tun`); optional disks from `/mnt/user/...` or `/mnt/cache/...` with `readonly` and an explicit
  absolute `path` (never below `/mnt/{user,cache}/polyseat`, never `..`, no `shift`); optional custom volumes of the workloads
  pool. No GPU, USB, proxy, block devices, other character devices.

The controller's `run_incus` allowlist for this daemon (`canary_command_allowed`, operation 9) is only: the read queries the policy and
status need, `storage create workloads dir source=<workspace>/storage-pools/workloads`, `profile device add default root disk path=/
pool=workloads`, `start NAME`, `stop NAME --timeout 120`, `stop NAME --force --timeout 10`, `config set NAME boot.autostart=false`, `admin shutdown
--timeout 60` (`NAME` is validated against the instance-name pattern; `start NAME` has exactly that shape and is used only by
`workloads-instance-start`). Not init, delete, exec, file, device or image commands: those are the operator's (below).

**Storage pool**: `dir`, as play's. The ZFS driver would give snapshots and block volumes (the plan's `/var/lib/docker` zvol), but it needs the real
`zfs`/`zpool` in incusd's PATH (denied on purpose: the daemon would be able to create and destroy datasets under the pool's source),
datasets mounted by Incus below `cache/polyseat`, and a source dataset of its own; not clearly safe here. Docker's `overlay2` on a directory in
a ZFS dataset works on Tower (ZFS 2.4.4, kernel 6.18). Snapshots are `zfs snapshot` of `cache/polyseat` by the owner's own backup tooling.

## Settings (WebUI: Settings, Workloads)

| key | default | |
|---|---|---|
| `WORKLOADS_ENABLED` | `no` | start the daemon at array start (owner builds) |
| `WORKLOADS_INSTANCES` | empty | names separated by spaces, e.g. `ubuntudev`; empty allows nothing; changes apply to the next policy check |
| `WORKLOADS_MEMORY_MB` | `0` | `memory.max` of the whole group (daemon and containers), 0 = unlimited; next start |
| `WORKLOADS_CPUS` | empty | cpuset of the group (`0-15`, `0-7,16-19`), checked against the host's CPUs; empty = all; next start |

The memory and CPU settings are locked while the daemon runs.

## Operator commands (on Tower, as root)

Instances are created and changed with the bundled `incus` client against the workloads socket, never through the controller:

```sh
inc() { env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/var/run/polyseat-unraid \
  INCUS_DIR=/mnt/cache/polyseat/workloads/incus INCUS_CONF=/var/run/polyseat-unraid/workloads-client \
  /usr/local/polyseat-unraid/current/payload/bin/incus "$@"; }
```

**Throwaway test container** (what to run first; nothing production is touched; use a test MAC, never the VM's):

```sh
C=/usr/local/emhttp/plugins/polyseat-unraid/scripts/polyseatctl
cat /sys/class/net/br0/address                                   # note it: it must not change
$C config-set WORKLOADS_INSTANCES="ubuntudev-test"               # list it BEFORE creating it, or it is stopped as unlisted
$C workloads-start && until [ "$($C workloads-status | jq -r .state)" = running ]; do sleep 2; done
grep -E '^(nft_chain_nat|nft_masq|nft_nat|nft_ct|nft_compat|overlay) ' /proc/modules | cut -d' ' -f1   # loaded by the controller
inc init images:ubuntu/24.04 ubuntudev-test --storage workloads --config boot.autostart=false \
  --config security.nesting=true --config security.syscalls.intercept.mknod=true --config security.syscalls.intercept.setxattr=true \
  --config linux.kernel_modules=overlay,nft_ct,nft_nat                  # already loaded: Incus must not need the (stubbed) modprobe
inc config device add ubuntudev-test tun unix-char source=/dev/net/tun path=/dev/net/tun        # devices BEFORE the first start
inc config device add ubuntudev-test eth0 nic nictype=bridged parent=br0 name=enp1s0 hwaddr=52:54:00:aa:bb:01
inc start ubuntudev-test && inc list
cat /sys/class/net/br0/address                                   # unchanged?
inc exec ubuntudev-test -- sh -c 'ip -br a; ls -l /dev/net/tun; cat /proc/self/cgroup; cat /sys/fs/cgroup/cgroup.controllers'
inc exec ubuntudev-test -- sh -c 'apt-get update -qq && apt-get install -y -qq docker.io'
inc exec ubuntudev-test -- docker run --rm hello-world
inc exec ubuntudev-test -- sh -c 'cat /sys/fs/cgroup/cgroup.controllers; systemctl show -p MemoryCurrent --value init.scope'  # cpu memory pids ...; a number
inc exec ubuntudev-test -- docker run --rm --cpus 0.5 --memory 64m --pids-limit 64 alpine true          # accepted, no warning
inc exec ubuntudev-test -- docker run --rm --memory 64m alpine sh -c 'x=a; while :; do x=$x$x; done'; echo "rc=$? (137 = OOM-killed)" 
inc exec ubuntudev-test -- sh -c 'iptables -S | head -3; nft list ruleset | head -3'
# the policy: a forbidden change must stop it within ~10 s and log it
inc config set ubuntudev-test security.privileged=true; sleep 15; inc list -c ns; tail -3 /var/log/polyseat-unraid/polyseat-unraid.log
inc config unset ubuntudev-test security.privileged
# the lifecycle: clean stop, record, reopen
$C workloads-stop --wait 600; ls -l /mnt/cache/polyseat/workloads/clean-stop.json; $C workloads-status | jq .state
$C workloads-start                                               # reopens; clean-stop.used.json is left behind
until [ "$($C workloads-status | jq -r .state)" = running ]; do sleep 2; done; inc list
# with a play session running at the same time (WebUI Start), both daemons up: play-stop must leave workloads alone and the other way round
```

Remove the test container with `inc delete -f ubuntudev-test` (the controller never deletes) and take it out of `WORKLOADS_INSTANCES`.

**The production container** follows PLAN.md section 4 with these differences: the pool is `workloads` (no zvol/ZFS volume; if a separate
`/var/lib/docker` is wanted, a custom volume of the `dir` pool); `inc` instead of `incus --project ubuntudev` (one project, `default`); the
rsync wrapper's `ssh ... incus exec` becomes `ssh root@tower "$(declare -f inc); inc exec ubuntudev --force-noninteractive -- ..."`; the NIC
`hwaddr=52:54:00:90:c2:d9` is added **after the final sync and after the VM is shut down and its autostart disabled**
(`inc config device add ubuntudev eth0 nic nictype=bridged parent=br0 name=enp1s0 hwaddr=52:54:00:90:c2:d9`); `boot.autostart=true`,
`boot.autostart.priority=10`, `boot.host_shutdown_timeout=120` and `limits.memory` are set last. List `ubuntudev` in
`WORKLOADS_INSTANCES` first. `/dev/net/tun`, nesting and the syscall interception are set before the first start (a hot-plug into a
running container is exactly what Tower's rootfs made fail for play before the `switch_root` fix; the same fix is in this daemon, untested for it).

**Rollback** (any time before the VM is deleted): `inc stop ubuntudev`, `inc config set ubuntudev boot.autostart=false`, then
`virsh autostart UbuntuServer --enable; virsh start UbuntuServer`. To retire the daemon: `$C workloads-stop --wait 600`,
`config-set WORKLOADS_ENABLED=no`. The workspace and settings are never removed by the plugin (`uninstall` refuses while the
daemon runs).

## Open points

- ~~No cgroup controllers inside the containers~~: done in 2026.11.02.4 (*cgroup layout* above). Up to 2026.11.02.3 docker in the
  container refused `cpus:` ("NanoCPUs can not be set") and discarded memory/pids limits. With controllers, compose files'
  `mem_limit`s are enforced again, as they were in the VM.
- **No lxcfs in the bundle**: `/proc/meminfo`, `/proc/cpuinfo` and `/proc/uptime` inside the container show the host's.
- **uid range shared with the seats**: both daemons use the same subuid block and neither isolates its idmap; separation between a
  seat and the dev container rests on the namespaces, as between two seats.
- **Autostart is Incus's**: instances with `boot.autostart=true` start before the first policy check (seconds); see the policy section.
- ~~Quota of `cache/polyseat` (150 GB) must be raised before the container's data (about 100-150 GB compressed) is copied~~:
  done on 2026-11-02.
