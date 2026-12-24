#!/bin/bash
# Runs inside the test container and plays both sides: the container is the host, and below it one seat with its own
# users, processes, mounts and network, in the cgroup a real seat would have.
#
#   seat.sh COMMAND...   starts the seat, runs COMMAND as root on the "host", and ends with its result
#   seat.sh boot         process 1 of the seat, still with the host's users
#   seat.sh inside       the same process with the seat's own users
#   seat.sh session      sway for the player, started again whenever it ends, as systemd would
set -eu

case ${1:-} in
boot)
	ip link set lo up
	# As systemd does it: nothing is taken from an address that no route leads to.
	echo 2 >/proc/sys/net/ipv4/conf/default/rp_filter
	# A second step, because a new /proc may not be mounted from new users as long as docker covers parts of the old one.
	exec unshare --user --map-users=0:1000000:65536 --map-groups=0:1000000:65536 --setuid 0 --setgid 0 --mount "$0" inside
	;;
inside)
	mount -t tmpfs tmpfs /run
	# As LXC makes it: a file system of the seat's own, on it the host's devices, each on top of an empty file.
	mkdir /run/dev
	mount -t tmpfs -o mode=755 tmpfs /run/dev
	mkdir /run/dev/input /run/dev/pts /run/dev/shm
	for device in null zero full random urandom tty; do
		: >"/run/dev/$device"
		mount --bind "/dev/$device" "/run/dev/$device"
	done
	mount -t devpts -o newinstance,ptmxmode=666,mode=620,gid=5 devpts /run/dev/pts
	mount -t tmpfs -o mode=1777 tmpfs /run/dev/shm
	ln -s pts/ptmx /run/dev/ptmx
	ln -s /proc/self/fd /run/dev/fd
	mount --move /run/dev /dev
	rmdir /run/dev
	# As systemd does it: what is mounted in the seat from now on is there in its sandboxes, too.
	mount --make-rshared /
	mount -t tmpfs tmpfs /tmp
	mount -t tmpfs tmpfs /home
	install -d -m 700 -o 1000 -g 1000 /run/user/1000 /home/player
	install -d -m 1777 /tmp/.X11-unix
	setpriv --reuid 1000 --regid 1000 --clear-groups env -i PATH=/usr/local/bin:/usr/bin HOME=/home/player USER=player LANG=C.UTF-8 \
		XDG_RUNTIME_DIR=/run/user/1000 XDG_SESSION_TYPE=wayland WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1 \
		LIBSEAT_BACKEND=noop XKB_DEFAULT_LAYOUT=de "$0" session &
	# Process 1 has to collect every orphan of the seat. Bash does that while it waits.
	while :; do wait -n || true; sleep 0.05; done
	;;
session)
	while :; do
		# A test may want another keyboard, and then ends this sway.
		if [ -e /tmp/layout ]; then
			XKB_DEFAULT_LAYOUT=$(cat /tmp/layout)
			export XKB_DEFAULT_LAYOUT
		fi
		sway -c /etc/seat.config >>/tmp/sway.log 2>&1 || true
		sleep 0.2
	done
	;;
*)
	root=/cg/polyseat
	payload=$root/daemon/lxc.payload.seat1
	mkdir -p /cg /run/user/1000
	mount -t cgroup2 none /cg
	mkdir -p "$payload/user.slice/user@1000.service/app.slice/polyseat-sway.service" "$root/daemon/lxc.payload.seat2"
	# What a path that leaves the seat would find.
	echo "the host's own" >/run/host-secret
	(
		echo "$BASHPID" >"$payload/user.slice/user@1000.service/app.slice/polyseat-sway.service/cgroup.procs"
		exec unshare --pid --fork --kill-child --mount --mount-proc --net --ipc --uts "$0" boot
	) &
	for _ in $(seq 100); do
		for socket in /proc/[0-9]*/root/run/user/1000/sway-ipc.1000.*.sock; do
			[ ! -S "$socket" ] || break 2
		done
		sleep 0.05
	done
	status=0
	"$@" || status=$?
	exit "$status"
	;;
esac
