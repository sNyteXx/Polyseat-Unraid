#!/bin/sh
# WIP / DO NOT USE. Builds the controller/WebUI/event package as a deterministic
# Slackware-style .txz. Build host only: refuses on Unraid and never installs anything.
# usage: build-plugin-package.sh VERSION OUTDIR GATE   (GATE: closed | test-host)
# Optional environment: POLYSEATD_SHA256 (pin the daemon bundle), POLYSEAT_APPROVAL_MODE=signed|owner (default signed),
# POLYSEAT_BOARD=DIR/polyseat-board (owner builds: the phone board as build-board.sh wrote it, with its three companions),
# POLYSEAT_HELPER=FILE.apk (next to POLYSEAT_BOARD: the helper for Android tablets, signed, which the board hands out).
# Owner approval mode (an Unraid admin's click in the WebUI replaces the signed per-session token) exists only together
# with GATE canary, and GATE canary is only built here for it: the signed canary package stays build-canary-package.py's.
set -eu

die() { printf 'BLOCKED: %s\n' "$1" >&2; exit 2; }

[ ! -e /etc/unraid-version ] || die 'never run the package build on Unraid'
[ "$#" -eq 3 ] || die 'usage: build-plugin-package.sh VERSION OUTDIR GATE'
version=$1
outdir=$2
gate=$3

case "$version" in
  [0-9][0-9][0-9][0-9].[0-9][0-9].[0-9][0-9]*) ;;
  *) die 'VERSION must look like YYYY.MM.DD[suffix]' ;;
esac
case "$version" in
  *[!0-9A-Za-z.]*) die 'VERSION may contain only digits, letters and dots' ;;
esac
mode=${POLYSEAT_APPROVAL_MODE:-signed}
case "$mode" in
  signed | owner) ;;
  *) die 'POLYSEAT_APPROVAL_MODE must be signed or owner' ;;
esac
case "$gate" in
  closed | test-host) [ "$mode" = signed ] || die 'POLYSEAT_APPROVAL_MODE=owner needs GATE canary' ;;
  canary) [ "$mode" = owner ] || die 'GATE canary needs POLYSEAT_APPROVAL_MODE=owner here; the signed canary package is built by build-canary-package.py in a separately approved job' ;;
  *) die 'GATE must be closed or test-host; "open" is reserved for a separately approved release job' ;;
esac
if [ ! -d "$outdir" ] || [ -L "$outdir" ]; then die 'OUTDIR must be an existing real directory'; fi
board=${POLYSEAT_BOARD:-}
if [ -n "$board" ]; then
  # A signed build refuses every verb of the board, and on Unraid the files of a package take up memory.
  [ "$mode" = owner ] || die 'POLYSEAT_BOARD needs POLYSEAT_APPROVAL_MODE=owner: a signed build cannot use the phone board'
  case "$board" in
    */polyseat-board) board=${board%/*} ;;
    *) die 'POLYSEAT_BOARD must be the path of the polyseat-board that build-board.sh wrote' ;;
  esac
  for f in polyseat-board polyseat-board.licenses.txt polyseat-board.version SHA256SUMS; do
    if [ ! -f "$board/$f" ] || [ -L "$board/$f" ]; then die "missing for the phone board: $board/$f"; fi
  done
  # The list must name all three: a file it leaves out would pass unseen.
  [ "$(awk '{printf "%s ", $2}' "$board/SHA256SUMS")" = 'polyseat-board polyseat-board.licenses.txt polyseat-board.version ' ] ||
    die "the phone board's SHA256SUMS does not list what build-board.sh writes"
  (cd "$board" && sha256sum --check --strict --status SHA256SUMS) || die "the phone board's files do not match their SHA256SUMS"
  board_version=$(cat "$board/polyseat-board.version")
  case "$board_version" in
    '' | *[!0-9A-Za-z.-]*) die 'the phone board has no usable version' ;;
  esac
fi
helper=${POLYSEAT_HELPER:-}
if [ -n "$helper" ]; then
  [ -n "$board" ] || die 'POLYSEAT_HELPER needs POLYSEAT_BOARD: only the phone board hands the helper out'
  if [ ! -f "$helper" ] || [ -L "$helper" ]; then die "missing: the helper for Android: $helper"; fi
  [ "$(head -c 2 -- "$helper")" = PK ] || die 'POLYSEAT_HELPER is not an APK'
fi
# The archive is written after changing into the staging directory, so the path must be absolute.
outdir=$(cd "$outdir" && pwd -P)

here=$(cd "$(dirname "$0")" && pwd)
src="$here/../plugin/src/emhttp"
[ -f "$src/scripts/polyseatctl" ] || die 'plugin sources not found'

package="polyseat-unraid-$version-noarch-1.txz"
[ ! -e "$outdir/$package" ] || die "refusing to overwrite $package"

stage=$(mktemp -d "${TMPDIR:-/tmp}/polyseat-pkg.XXXXXXXX")
case "$stage" in
  */polyseat-pkg.*) ;;
  *) die 'unexpected staging directory' ;;
esac
dest="$stage/usr/local/emhttp/plugins/polyseat-unraid"
mkdir -p "$dest" "$stage/install"
cp -R "$src/." "$dest/"

ctl="$dest/scripts/polyseatctl"
[ "$(grep -c '^POLYSEAT_RELEASE_GATE="closed"' "$ctl")" -eq 1 ] || die 'release gate line not found exactly once'
sed -i "s/^POLYSEAT_RELEASE_GATE=\"closed\"/POLYSEAT_RELEASE_GATE=\"$gate\"/" "$ctl"
grep -q "^POLYSEAT_RELEASE_GATE=\"$gate\"" "$ctl" || die 'could not set the release gate'
[ "$(grep -c '^POLYSEAT_APPROVAL_MODE="signed"' "$ctl")" -eq 1 ] || die 'approval mode line not found exactly once'
sed -i "s/^POLYSEAT_APPROVAL_MODE=\"signed\"/POLYSEAT_APPROVAL_MODE=\"$mode\"/" "$ctl"
grep -q "^POLYSEAT_APPROVAL_MODE=\"$mode\"" "$ctl" || die 'could not set the approval mode'
# Optional (CI): pin the exact polyseat daemon bundle (polyseat-daemon.tar) built in the same run. Without a pin the controller
# refuses to stage or run any daemon.
if [ -n "${POLYSEATD_SHA256:-}" ]; then
  printf '%s' "$POLYSEATD_SHA256" | grep -Eqx '[0-9a-f]{64}' || die 'POLYSEATD_SHA256 must be 64 lowercase hex digits'
  [ "$(grep -c '^POLYSEATD_SHA256=""$' "$ctl")" -eq 1 ] || die 'polyseatd pin line not found exactly once'
  sed -i "s/^POLYSEATD_SHA256=\"\"$/POLYSEATD_SHA256=\"$POLYSEATD_SHA256\"/" "$ctl"
  grep -q "^POLYSEATD_SHA256=\"$POLYSEATD_SHA256\"$" "$ctl" || die 'could not pin polyseatd'
fi
# The controller runs the board in place, from the package's own directory, and only if it is the program pinned here.
if [ -n "$board" ]; then
  mkdir "$dest/bin"
  cp -- "$board/polyseat-board" "$board/polyseat-board.licenses.txt" "$dest/bin/"
  [ -z "$helper" ] || cp -- "$helper" "$dest/bin/polyseat-helper.apk"
  for pin in "BOARD_SHA256 $(sha256sum -- "$dest/bin/polyseat-board" | awk '{print $1}')" "BOARD_VERSION $board_version"; do
    name=${pin%% *}
    [ "$(grep -c "^$name=\"\"\$" "$ctl")" -eq 1 ] || die "$name line not found exactly once"
    sed -i "s/^$name=\"\"\$/$name=\"${pin#* }\"/" "$ctl"
    grep -q "^$name=\"${pin#* }\"\$" "$ctl" || die "could not pin $name"
  done
fi

# Normalize every shipped directory, including install/usr/local ancestors.
# The outer mktemp directory stays private (0700); it is not part of the archive.
# Caller umasks such as 077 (CI) or 002 (shared development) must not leak into it.
find "$stage" -mindepth 1 -type d -exec chmod 0755 {} +
find "$dest" -type f -exec chmod 0644 {} +
chmod 0755 "$dest/scripts/polyseatctl" "$dest/event/disks_mounted" "$dest/event/stopping_svcs"
[ -z "$board" ] || chmod 0755 "$dest/bin/polyseat-board"
printf '%s\n' \
  'polyseat-unraid: Polyseat/Incus runtime controller (WIP, gated)' \
  'polyseat-unraid:' \
  'polyseat-unraid: Experimental. Not for production use.' > "$stage/install/slack-desc"
chmod 0644 "$stage/install/slack-desc"

(
  cd "$stage"
  tar --sort=name --owner=0 --group=0 --numeric-owner --mtime='@0' --format=gnu \
    -cf - install usr | xz -9e -T1 > "$outdir/$package"
)
# Remove only the staging tree created above, after the path guard.
rm -rf "$stage"

sha256sum -- "$outdir/$package" | awk '{print $1 "  '"$package"'"}'
