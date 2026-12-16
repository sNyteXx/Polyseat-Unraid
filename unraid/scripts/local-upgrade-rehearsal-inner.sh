#!/bin/bash
# Inside the disposable rehearsal container only (see local-upgrade-rehearsal.sh).
set -euo pipefail
[[ -f /.dockerenv && ! -e /etc/unraid-version ]] || { echo 'container only' >&2; exit 2; }
res=/out/summary.txt; : > "$res"
pass() { printf 'PASS %s\n' "$1" | tee -a "$res"; }
fail() { printf 'FAIL %s\n' "$1" | tee -a "$res"; exit 1; }
trap 'cp /sb/var/log/polyseat-unraid/polyseat-unraid.log /out/controller.log 2>/dev/null; chmod -R a+rX /out 2>/dev/null || true' EXIT

# A sandbox root for the real controller: both bundles signed with a throwaway key, an owner build, the dataset as a directory.
root=/sb pool=/sb/mnt/cache/polyseat flash=/sb/boot/config/plugins/polyseat-unraid
mkdir -p "$flash/bundles" "$pool" "$root/etc" "$root/proc/self" /var/lib/polyseat-lxc/rootfs
chmod 0755 "$pool"
: > "$root/proc/self/mountinfo"
printf 'version="7.4.1"\n' > "$root/etc/unraid-version"
ssh-keygen -q -t ed25519 -N '' -f /tmp/key
printf 'polyseat-unraid-release namespaces="polyseat-unraid-bundle" %s\n' "$(cut -d' ' -f1,2 /tmp/key.pub)" > "$flash/allowed_signers"
put_bundle() { # old|new
  cp /in/"$1"/* "$flash/bundles/"
  ssh-keygen -q -Y sign -f /tmp/key -n polyseat-unraid-bundle "$flash/bundles/$(basename /in/"$1"/*.manifest.json)" 2>/dev/null
}
printf 'WORKLOADS_INSTANCES="devbox"\n' > "$flash/polyseat-unraid.cfg"
# An unprivileged container's IDs; small enough for a developer machine that is itself a container.
printf 'root:1000000:10000000\n' > /etc/subuid; printf 'root:1000000:10000000\n' > /etc/subgid

ctl() ( # commands run inside the controller, as the sandbox's owner build
  # shellcheck disable=SC1090,SC2034
  { source <(sed '$d' /in/emhttp/scripts/polyseatctl)
    POLYSEAT_ROOT=$root POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner APPROVED=1
    init_paths; SCHEMA=/in/emhttp/schema.json PERSIST_MIN_FREE_KB=1 LOG_ENABLED=1
    mkdir -p "$RUN_DIR" "$LOG_DIR"; }
  "$@"
)
# The LAN the dev box is on: a bridge Incus does not manage. Incus gets the controller's read-only nft, as on Tower.
ip link add br0 type bridge && ip link set br0 up
# shellcheck disable=SC2016  # expanded inside the controller
deny=$(ctl eval 'wl_enter; lxc_mount_real "$CANARY_DENY_DIR"')
# shellcheck disable=SC2016  # expanded inside the controller
ctl eval 'wl_enter; mkdir -p "$(dirname "$(lxc_mount_real "$CANARY_DENY_DIR")")"; canary_deny_tools_prepare' || fail 'deny-tools'
ports() { ip -o link show master br0 | wc -l; }
version_of() { jq -r .incus_version /in/"$1"/*.manifest.json; }
old_version=$(version_of old) new_version=$(version_of new)
slot() { readlink -f "$root/usr/local/polyseat-unraid/current"; }

daemon=0
enter() { # play|workloads
  ws=$1
  case $ws in
    play) data=$pool/incus storage=default box=seat1 ;;
    workloads) data=$pool/workloads storage=workloads box=devbox ;;
  esac
  INCUS_DIR=$data/incus
}
inc() { env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root INCUS_DIR="$INCUS_DIR" timeout 120 "$(slot)/payload/bin/incus" "$@"; }
daemon_up() { # the entered workspace, opened by the controller's own rules
  # shellcheck disable=SC2016  # expanded inside the controller
  case $ws in
    play) ctl eval 'read_pointer; workspace_enter play; persist_state_prepare "$PTR_CURRENT"' ;;
    workloads) ctl eval 'read_pointer; wl_enter; wl_state_prepare "$PTR_CURRENT"' ;;
  esac || fail "$ws: the controller does not open the workspace"
  mkdir -p /sys/fs/cgroup/daemon
  ( echo "$BASHPID" > /sys/fs/cgroup/daemon/cgroup.procs
    exec env -i PATH="$deny:$(slot)/payload/tools:/usr/sbin:/usr/bin:/sbin:/bin" HOME=/root LANG=C INCUS_DIR="$INCUS_DIR" \
      INCUS_EXEC_PATH="$(slot)/payload/bin/incusd" INCUS_SKIP_INSTANCE_TYPES=true INCUS_SECURITY_APPARMOR=false \
      "$(slot)/payload/bin/incusd" --group "" --logfile "/out/incusd-$ws.log" ) >> "/out/incusd-$ws.out" 2>&1 &
  daemon=$!
  for _ in $(seq 60); do inc info >/dev/null 2>&1 && return 0; kill -0 "$daemon" 2>/dev/null || break; sleep 1; done
  tail -n 20 "/out/incusd-$ws.out" "/out/incusd-$ws.log" >&2
  fail "$ws: the daemon did not come up"
}
daemon_down() { # every instance stopped, the daemon gone by itself, then the record the controller writes
  local instances
  inc stop --all >/dev/null 2>&1 || true
  instances=$(inc query '/1.0/instances?recursion=1' | jq '[.[] | {name, status, autostart: (.config["boot.autostart"] // "")}]')
  [[ $(ports) == 0 ]] || fail "$ws: a stopped container left its port on br0"
  inc admin shutdown --timeout 60 >/dev/null || fail "$ws: admin shutdown"
  wait "$daemon" || true
  ctl eval "DATA_REAL=$data; write_json_atomic \"\$DATA_REAL/clean-stop.json\" \"\$(jq -n --argjson i '$instances' \
    '{schema: 1, archive_sha256: \"\", stopped_at: 1, instances: \$i}')\""
}
serves() { inc query /1.0 | jq -r .environment.server_version; }
box_ok() { # marker... : the container runs unprivileged, its volume is there and it still has these files
  local m state=''
  # The permanent container comes up with its daemon (boot.autostart), a seat only when it is asked to.
  if [[ $ws == workloads && $# -gt 0 ]]; then
    for _ in $(seq 30); do state=$(inc query "/1.0/instances/$box/state" | jq -r .status); [[ $state != Running ]] || break; sleep 1; done
    [[ $state == Running ]] || fail "$ws: $box did not start by itself on $(serves) ($state)"
  else
    inc start "$box" || { inc info "$box" --show-log >&2 || true; fail "$ws: $box does not start on $(serves)"; }
  fi
  [[ $(inc exec "$box" -- /bin/busybox cat /proc/self/uid_map | awk '{print $2}') -ge 1000000 ]] || fail "$ws: $box is not unprivileged"
  if [[ $ws == workloads ]]; then
    [[ $(ports) == 1 && $(ip -o link show master br0) == *" fe:"* ]] || { ip -d link show master br0 >&2; fail "$ws: $box has no port on br0, or one whose MAC br0 would adopt"; }
    # What the supervisor asks every few seconds; it stops a container that it finds outside its policy.
    m=$(ctl eval 'wl_enter; wl_policy_check') || fail "$ws: the policy check cannot read Incus $(serves)"
    [[ -z $m ]] || fail "$ws: outside the policy under $(serves): $m"
    [[ $(inc exec "$box" -- /bin/busybox ip link show enp1s0) == *52:54:00:90:c2:d9* ]] || fail "$ws: $box has no network card"
  fi
  for m in "$@"; do
    [[ $(inc exec "$box" -- /bin/busybox cat "/root/$m" "/data/$m" | sort -u) == "$m" ]] || fail "$ws: $m is gone from $box"
  done
}
mark() { inc exec "$box" -- /bin/busybox sh -c "echo $1 > /root/$1; echo $1 > /data/$1"; }

put_bundle old
ctl cmd_activate "$(basename /in/old/*.tar.gz .tar.gz)" || fail 'activate the old bundle'
for ws in workloads play; do
  enter "$ws"
  daemon_up
  [[ $(serves) == "$old_version" ]] || fail "$ws: serves $(serves)"
  inc storage create "$storage" dir source="$INCUS_DIR/storage-pools/$storage" >/dev/null 2>&1 || inc storage create "$storage" dir >/dev/null
  inc profile device add default root disk path=/ pool="$storage" >/dev/null
  inc image import "$(slot)/payload/share/canary/busybox.tar.gz" --alias bb >/dev/null
  if [[ $ws == workloads ]]; then   # the settings the dev box has
    inc init bb "$box" -c security.nesting=true -c security.syscalls.intercept.mknod=true \
      -c security.syscalls.intercept.setxattr=true -c boot.autostart=true >/dev/null 2>&1
    inc config device add "$box" eth0 nic nictype=bridged parent=br0 name=enp1s0 hwaddr=52:54:00:90:c2:d9 >/dev/null
  else
    inc init bb "$box" -c boot.autostart=false >/dev/null 2>&1
  fi
  inc storage volume create "$storage" keep >/dev/null
  inc storage volume attach "$storage" keep "$box" keep /data >/dev/null
  box_ok; mark from-old
  inc snapshot create "$box" before >/dev/null
  daemon_down
  pass "$ws: $old_version made $box with a volume and a snapshot, and stopped cleanly"
done

put_bundle new
ctl cmd_play_start > /tmp/refused 2>&1 && fail 'play-start took a bundle of another Incus version'
[[ $(slot) == */"$(basename /in/old/*.tar.gz .tar.gz)" ]] || fail 'the runtime changed without runtime-upgrade'
ctl cmd_runtime_upgrade || fail 'runtime-upgrade'
[[ $(slot) == */"$(basename /in/new/*.tar.gz .tar.gz)" ]] || fail 'the new runtime is not the active one'
pass "runtime-upgrade took both workspaces from $old_version to $new_version"
for ws in workloads play; do
  enter "$ws"
  daemon_up
  [[ $(serves) == "$new_version" ]] || fail "$ws: serves $(serves)"
  inc config show "$box" > "/out/$ws-config-$new_version.yaml"
  box_ok from-old; mark from-new
  [[ $(inc query "/1.0/instances/$box/snapshots") == *"/$box/snapshots/before"* ]] || fail "$ws: the snapshot is gone"
  daemon_down
  daemon_up; box_ok from-old from-new; daemon_down
  pass "$ws: $new_version opened the database, ran $box with its volume and snapshot, and reopened after a clean stop"
done

ctl cmd_runtime_revert || fail 'runtime-revert'
for ws in workloads play; do
  enter "$ws"
  daemon_up
  [[ $(serves) == "$old_version" ]] || fail "$ws: serves $(serves)"
  box_ok from-old from-new
  [[ $(inc query "/1.0/instances/$box/snapshots") == *"/$box/snapshots/before"* ]] || fail "$ws: the snapshot is gone"
  daemon_down
  pass "$ws: back on $old_version with the old database; $box kept what it wrote under $new_version"
done

put_bundle new
ctl cmd_runtime_upgrade || fail 'the second runtime-upgrade'
enter workloads; daemon_up; box_ok from-old from-new; inc init bb another >/dev/null; daemon_down
ctl cmd_runtime_revert > /tmp/refused 2>&1 && fail 'runtime-revert forgot an instance made since'
grep -q 'added or removed since the upgrade' /tmp/refused || { cat /tmp/refused >&2; fail 'runtime-revert refused for another reason'; }
pass 'upgraded again; a revert over an instance made since is refused'
echo REHEARSAL-OK | tee -a "$res"
