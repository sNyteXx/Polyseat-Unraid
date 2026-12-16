#!/bin/bash
# Local rehearsal of another Incus version under existing workspaces: two real runtime bundles, real incusd processes and
# databases, and the controller's own runtime-upgrade and runtime-revert. Developer machine only (Docker, privileged but
# disposable, no network, no GPU); it never touches an installed Polyseat or its Incus.
# Usage: local-upgrade-rehearsal.sh OLD_BUNDLE.tar.gz NEW_BUNDLE.tar.gz OUT_DIR   (each <sha256>.tar.gz with its .manifest.json beside it)
set -euo pipefail
[[ ! -e /etc/unraid-version ]] || { echo 'never run this on Unraid' >&2; exit 2; }
[[ $# -eq 3 ]] || { sed -n '2,5p' "$0" >&2; exit 64; }
old=$(readlink -f "$1") new=$(readlink -f "$2") out=$(readlink -m "$3")
repo=$(cd "$(dirname "$0")/../.." && pwd)
command -v docker >/dev/null || { echo 'docker required' >&2; exit 2; }
for bundle in "$old" "$new"; do
  [[ -f $bundle && -f ${bundle%.tar.gz}.manifest.json && $(basename "$bundle" .tar.gz) == "$(sha256sum "$bundle" | cut -d' ' -f1)" ]] ||
    { echo "$bundle must be <sha256>.tar.gz with a matching hash and its manifest beside it" >&2; exit 2; }
done
mkdir -p "$out"
tag=polyseat-hook-rehearsal:$(sha256sum "$repo/unraid/scripts/dev/hook-rehearsal.Dockerfile" | cut -c1-12)
docker image inspect "$tag" >/dev/null 2>&1 ||
  docker build -q -t "$tag" -f "$repo/unraid/scripts/dev/hook-rehearsal.Dockerfile" "$repo/unraid/scripts/dev" >/dev/null
started=$SECONDS
docker run --rm --privileged --cgroupns=private --network none --memory 4g --cpus 4 --pids-limit 4096 \
  --tmpfs /sb:exec,size=2500m --tmpfs /tmp:exec,size=256m \
  -v "$old:/in/old/$(basename "$old"):ro" -v "${old%.tar.gz}.manifest.json:/in/old/$(basename "$old" .tar.gz).manifest.json:ro" \
  -v "$new:/in/new/$(basename "$new"):ro" -v "${new%.tar.gz}.manifest.json:/in/new/$(basename "$new" .tar.gz).manifest.json:ro" \
  -v "$repo/unraid/plugin/src/emhttp:/in/emhttp:ro" -v "$repo/unraid/scripts/local-upgrade-rehearsal-inner.sh:/in/inner.sh:ro" \
  -v "$out:/out" "$tag" bash /in/inner.sh
printf 'local_upgrade_rehearsal_seconds=%s\n' "$((SECONDS - started))" | tee "$out/timing.txt"
