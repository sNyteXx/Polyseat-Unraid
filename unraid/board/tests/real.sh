#!/usr/bin/env bash
# The service as the plugin package gets it, on a host that is a directory (host.mjs) but with a real seat: sway, terminals and
# a game that does not want to end, in the container of tests/seatio. Says what everything costs. Needs docker, node and
# openssl; the pictures it takes of the seat go to OUT, if that is set.
#
#     real.sh [PROGRAM]     the program, or one that is built now
set -euo pipefail
board=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
target=${CARGO_TARGET_DIR:-$board/target} image=polyseat-board-seatio triple=x86_64-unknown-linux-musl
bash "$board/tests/seatio/run.sh" --image
program=${1:-}
if [[ -z $program ]]; then
  export CC_x86_64_unknown_linux_musl=${CC_x86_64_unknown_linux_musl:-gcc}
  (cd "$board" && cargo build --quiet --release --locked --target "$triple" --package polyseat-board)
  program=$target/$triple/release/polyseat-board
fi
HASH=0123456789abcdef0123456789abcdef01234567 certs=$target/service-certs
bash "$board/tests/certs.sh" "$certs" "$HASH"
node=$(dirname "$(dirname "$(node -p process.execPath)")")
out=${OUT:-$(mktemp -d)}
# SYS_ADMIN for the namespaces, mounts and cgroups of the seat, NET_ADMIN for the addresses.
exec docker run --rm --name "$image-real-$$" --network none --memory 2g --cpus 4 --cap-add SYS_ADMIN --cap-add NET_ADMIN \
  --security-opt seccomp=unconfined --security-opt apparmor=unconfined \
  --volume "$board/tests/seatio/seat.sh:/usr/local/bin/seat.sh:ro" --volume "$board/tests/seatio/seat.config:/etc/seat.config:ro" \
  --volume "$board/tests:/tests:ro" --volume "$node:/node:ro" --volume "$(realpath "$program"):/usr/local/bin/board:ro" \
  --volume "$certs:/certs:ro" --volume "$certs/hosts:/etc/hosts:ro" --volume "$out:/out" \
  --env CERTS=/certs --env HASH="$HASH" --env NODE_EXTRA_CA_CERTS=/certs/ca.pem \
  "$image" seat.sh timeout --verbose 120 /node/bin/node /tests/real.mjs
