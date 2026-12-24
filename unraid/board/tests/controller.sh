#!/usr/bin/env bash
# The plugin's controller with the program it starts: the real polyseatctl and the real polyseat-board, each test as the root
# of a namespace of its own with the address, the certificate and the files that Unraid would have. Apart from each other the
# two are tested in unraid/tests/test_board.py and in service.sh; this is about what one says to the other. Needs cargo,
# python3, jq, openssl, unshare and ip; BOARD names a program that is there already.
#
#     controller.sh [part of a test's name]
set -euo pipefail
board=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
target=${CARGO_TARGET_DIR:-$board/target}
if [[ -z ${BOARD:-} ]]; then
  (cd "$board" && cargo build --quiet --locked --package polyseat-board)
  BOARD=$target/debug/polyseat-board
fi
export BOARD TESTS=$board/tests/controller.py CERTS=$target/controller-certs HASH=0123456789abcdef0123456789abcdef01234567
export PYTHONDONTWRITEBYTECODE=1
bash "$board/tests/certs.sh" "$CERTS" "$HASH"
# shellcheck disable=SC2016
one='said=$(unshare --map-root-user --net --mount --pid --fork --mount-proc bash -c "$inside" - "$1" 2>&1) && exit 0
  printf "%s\n" "$said"; exit 1'
# shellcheck disable=SC2016
export inside='set -e
  ip link set lo up; for net in 0 1; do ip address add "10.77.$net.1/32" dev lo; done
  for dir in /run /boot /var/local /mnt /root; do mount -t tmpfs none "$dir"; done
  mount --bind "$CERTS/hosts" /etc/hosts
  exec python3 "$TESTS" "$1"'
mapfile -t tests < <(python3 "$TESTS" --list "${1:-}")
((${#tests[@]})) || { echo "no test has ${1:-} in its name"; exit 2; }
# Four at a time: some of them measure how long the controller waits.
if printf '%s\n' "${tests[@]}" | xargs -P 4 -I '{}' timeout --verbose 90 bash -c "$one" - '{}'; then
  echo "${#tests[@]} tests passed"
else
  echo "not all of ${#tests[@]} tests passed"
  exit 1
fi
