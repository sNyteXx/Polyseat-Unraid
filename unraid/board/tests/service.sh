#!/usr/bin/env bash
# Builds the service with a stand-in for the seats and tests it on a host that is a directory (host.mjs), as the root of a
# namespace of its own: with a network that leads nowhere, names that exist nowhere else and mounts nobody else sees. Needs
# cargo, node, curl, openssl, unshare and ip; the page itself is tested too if PLAYWRIGHT and CHROME say where they are.
#
#     service.sh [part of a test's name]...
#
# Several can run at the same time if each has a directory of its own in CERTS.
set -euo pipefail
board=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
target=${CARGO_TARGET_DIR:-$board/target}
work=$target/service-test
export CERTS=${CERTS:-$target/service-certs} HASH=0123456789abcdef0123456789abcdef01234567
mkdir -p "$work"
rsync -a --delete --exclude /target --exclude /crates/seatio --exclude /tests "$board/" "$work/"
mkdir -p "$work/crates/seatio"
rsync -a --delete "$board/tests/fakeseat/" "$work/crates/seatio/"
# The lock file names what the real seatio needs, so this one is allowed to change; it is a copy.
(cd "$work" && CARGO_TARGET_DIR=$target/service cargo build --quiet --package polyseat-board)
export BOARD=${BOARD:-$target/service/debug/polyseat-board}
# The real one is built with musl. glibc sets 64 MB of addresses aside for every thread, and with seven of them busy at the
# same time the service would reach the limit it gives itself, without using any of that memory.
export MALLOC_ARENA_MAX=${MALLOC_ARENA_MAX:-2}
bash "$board/tests/certs.sh" "$CERTS" "$HASH"
export NODE_EXTRA_CA_CERTS=$CERTS/ca.pem
# What the app for Android says and understands is tested too if there is a JDK. It needs no Android.
if command -v javac > /dev/null; then
  export TALK=$CERTS-talk
  mkdir -p "$TALK"
  rm -f "$TALK/trust.p12"
  javac -encoding UTF-8 -sourcepath "$board/helper/android/src" -d "$TALK" "$board/helper/android/test/real/Talk.java"
  keytool -importcert -noprompt -alias ca -file "$CERTS/ca.pem" -keystore "$TALK/trust.p12" -storetype PKCS12 -storepass changeit 2> /dev/null
fi
# An address for each host at work, because the ports are always the same, one more for it to move to, and one of the
# internet.
# shellcheck disable=SC2016
exec unshare --map-root-user --net --mount bash -c 'mount --bind "$1" /etc/hosts; shift; ip link set lo up
  for i in {1..6}; do ip address add "10.77.0.$i/32" dev lo; ip address add "10.77.1.$i/32" dev lo; done; ip address add 203.0.113.7/32 dev lo
  exec node "$@"' - "$CERTS/hosts" "$board/tests/service.mjs" "$@"
