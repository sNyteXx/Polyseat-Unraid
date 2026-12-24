#!/usr/bin/env bash
# Runs crates/seatio/tests/live.rs against a real sway: every test in a container of its own, which
# is a host with a fresh seat on it. Needs docker, no network once the image is built, and no
# graphics card.
#
#     run.sh [NAME...]     all tests, or those whose name contains one of these
#     run.sh --image       only builds the image, for tests/real.sh
#     JOBS=2 run.sh        so many at a time, instead of one per processor and six at most
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
here=$PWD
image=polyseat-board-seatio
target=x86_64-unknown-linux-musl

# The image says which sources it was built from, so an outdated one is not tested against.
sources=$(cat Dockerfile ./*.c ./*.xml | sha256sum | cut -d ' ' -f 1)
built=$(docker image inspect --format '{{index .Config.Labels "sources"}}' "$image" 2>/dev/null || true)
if [[ $built != "$sources" ]]; then
  docker build --quiet --memory 2g --label "sources=$sources" --tag "$image" .
fi
if [[ ${1:-} == --image ]]; then exit; fi

# What holds the frame rate in every seat, as Polyseat has it.
fps=$(realpath ../../../../internal/seat/assets/fps.sh)

cd ../..
export CC_x86_64_unknown_linux_musl=${CC_x86_64_unknown_linux_musl:-gcc}
live=$(cargo test --locked --package seatio --target "$target" --test live --no-run \
  --message-format=json-render-diagnostics |
  sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1)
[[ -x $live ]] || { echo "cargo did not say where the test is" >&2; exit 1; }
mapfile -t tests < <("$live" --list --ignored --format terse "$@" | sed -n 's/: test$//p')
((${#tests[@]})) || { echo "no test has such a name" >&2; exit 1; }

jobs=${JOBS:-$(nproc)}
if [[ -z ${JOBS:-} ]] && ((jobs > 6)); then jobs=6; fi

logs=$(mktemp -d)
finish() {
  # Whatever ended this, nothing of it keeps running.
  docker ps --all --quiet --filter "name=^$image-$$-" | while read -r id; do
    docker rm --force "$id" >/dev/null
  done
  rm -rf "$logs"
}
trap finish EXIT

one() {
  local start=$SECONDS result=ok
  # SYS_ADMIN for the namespaces and the cgroups of the seat, NET_ADMIN for its network.
  docker run --rm --name "$image-$$-$1" --network none --memory 2g --cpus 4 \
    --cap-add SYS_ADMIN --cap-add NET_ADMIN \
    --security-opt seccomp=unconfined --security-opt apparmor=unconfined \
    --volume "$here/seat.sh:/usr/local/bin/seat.sh:ro" \
    --volume "$here/seat.config:/etc/seat.config:ro" \
    --volume "$fps:/usr/local/lib/polyseat-fps:ro" \
    --volume "$live:/usr/local/bin/live:ro" \
    "$image" seat.sh timeout --verbose 60 live --ignored --exact "$1" >"$logs/$1" 2>&1 || result=FAILED
  echo "$1 ... $result ($((SECONDS - start)) s)"
  if [[ $result == ok ]]; then rm "$logs/$1"; fi
}

for test in "${tests[@]}"; do
  while (($(jobs -pr | wc -l) >= jobs)); do wait -n; done
  one "$test" &
done
wait

failed=$(find "$logs" -type f | wc -l)
if ((failed)); then
  find "$logs" -type f -exec cat {} +
fi
echo "$((${#tests[@]} - failed)) of ${#tests[@]} passed"
((failed == 0))
