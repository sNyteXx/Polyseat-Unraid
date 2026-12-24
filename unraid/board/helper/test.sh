#!/usr/bin/env bash
# Runs test.ps1 in PowerShell's own container, every test in one of its own and several side by side: most of the time they wait.
#
#     test.sh [part of a test's name]
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
image=mcr.microsoft.com/powershell@sha256:810c4f1e0c9d23022c3ec18c50a6205ee4b60766f1739d329b2948df1fd7d5b0
mapfile -t tests < <(sed -n "s/^Test '\([^']*\)' .*/\1/p" "$here/test.ps1" | grep -F -- "${1:-}")
[[ ${#tests[@]} -gt 0 ]] || { echo "no test has that in its name" >&2; exit 2; }
docker image inspect "$image" >/dev/null 2>&1 || docker pull --quiet "$image" >/dev/null
# shellcheck disable=SC2016
printf '%s\0' "${tests[@]}" | xargs -0 -P 8 -I{} bash -c '
  said=$(docker run --rm --network none --memory 700m --cpus 2 -v "$1":/helper:ro "$2" \
    timeout 100 pwsh -NoProfile -File /helper/test.ps1 -Only "$3" 2>&1) || { echo "$said"; echo "FAILED: $3"; exit 1; }
  echo "$said"' - "$here" "$image" {}
echo "${#tests[@]} tests passed"
