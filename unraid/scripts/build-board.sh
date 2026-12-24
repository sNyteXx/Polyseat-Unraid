#!/bin/sh
# WIP / DO NOT USE. Builds polyseat-board, the phone board (unraid/board, docs/board.md): one static program for musl and
# the licence texts of everything inside it. Build host only: refuses on Unraid and installs nothing.
# usage: build-board.sh OUTDIR
# Writes to OUTDIR: polyseat-board, polyseat-board.version, polyseat-board.licenses.txt, SHA256SUMS.
# build-plugin-package.sh takes the four together (POLYSEAT_BOARD=OUTDIR/polyseat-board).
# Optional environment: CARGO_HOME, CARGO_TARGET_DIR (default unraid/board/target), CC_x86_64_unknown_linux_musl (default gcc).
#
# The same source gives the same bytes, wherever the checkout, Cargo's home and the target directory are: their paths are
# replaced in the program, and a path that is left stops the build (it would also tell the world the builder's name).
# Two things besides the source belong to the input: the toolchain, pinned in unraid/board/rust-toolchain.toml, and the C
# compiler, because the cryptography has parts in C and assembly.
set -eu
umask 022

die() { printf 'BLOCKED: %s\n' "$1" >&2; exit 2; }

[ ! -e /etc/unraid-version ] || die 'never build on Unraid'
[ "$#" -eq 1 ] || die 'usage: build-board.sh OUTDIR'
if [ ! -d "$1" ] || [ -L "$1" ]; then die 'OUTDIR must be an existing real directory'; fi
out=$(cd "$1" && pwd -P)
repo=$(cd "$(dirname "$0")/../.." && pwd -P)
board="$repo/unraid/board"
target=x86_64-unknown-linux-musl
for tool in cargo rustc readelf python3; do
  command -v "$tool" >/dev/null || die "missing on this build host: $tool"
done

# rustup reads the pin in this directory. Another cargo, or RUSTUP_TOOLCHAIN in the environment, would not.
cd "$board"
pin=$(sed -n 's/^channel = "\([0-9][0-9.]*\)"$/\1/p' rust-toolchain.toml)
[ -n "$pin" ] || die 'unraid/board/rust-toolchain.toml pins no toolchain'
have=$(rustc --version) || die "Rust $pin is not installed: rustup toolchain install"
case "$have" in
  "rustc $pin "*) ;;
  *) die "the board needs Rust $pin (unraid/board/rust-toolchain.toml), this is: $have" ;;
esac

cargo_home=${CARGO_HOME:-$HOME/.cargo}
target_dir=${CARGO_TARGET_DIR:-$board/target}
mkdir -p "$cargo_home" "$target_dir"
cargo_home=$(cd "$cargo_home" && pwd -P)
target_dir=$(cd "$target_dir" && pwd -P)

# The network is used here only, with whatever the environment says about proxies. Cargo.lock has the hash of every crate.
CARGO_HOME="$cargo_home" cargo fetch --locked

# Compiled offline and in an environment of its own: flags or profile settings of the person who builds would change the
# program without a trace. Of several replacements that fit, the compiler takes the last one, so what may lie inside the
# checkout comes after it.
closed() {
  env -i PATH="$PATH" HOME="$HOME" ${RUSTUP_HOME:+RUSTUP_HOME="$RUSTUP_HOME"} LC_ALL=C \
    CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$target_dir" CARGO_ENCODED_RUSTFLAGS="$flags" \
    CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-gcc}" "$@"
}
sep=$(printf '\037')
flags="--remap-path-prefix=$board=board${sep}--remap-path-prefix=$cargo_home=cargo${sep}--remap-path-prefix=$target_dir=target"
closed cargo build --release --locked --offline --target "$target" -p polyseat-board
bin="$target_dir/$target/release/polyseat-board"

# It has to run on a host whose libraries are none of its business: no loader, no shared library.
elf=$(LC_ALL=C readelf -W -h -l -d "$bin") || die 'cargo left no readable program'
case "$elf" in *X86-64*) ;; *) die 'the program is not for x86-64' ;; esac
case "$elf" in *INTERP* | *'(NEEDED)'*) die 'the program is not static' ;; esac
for path in "$board/" "$cargo_home/" "$target_dir/"; do
  if LC_ALL=C grep -aqF -e "$path" "$bin"; then die "the program contains a path of this machine: $path"; fi
done
version=$("$bin" version) || die 'the program does not run'
case "$version" in
  '' | *[!0-9A-Za-z.-]*) die "the program names no usable version: $version" ;;
esac

# Put in place together at the end, so that a build that fails leaves the four files of the one before alone.
work=$(mktemp -d "$out/.polyseat-board.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
closed cargo metadata --format-version 1 --locked --offline --filter-platform "$target" > "$work/metadata.json"
python3 "$repo/unraid/scripts/board-licenses.py" "$work/metadata.json" "$(closed rustc --print sysroot)" "$repo/LICENSE" \
  "$work/polyseat-board.licenses.txt"
rm "$work/metadata.json"
install -m 0755 "$bin" "$work/polyseat-board"
printf '%s\n' "$version" > "$work/polyseat-board.version"
(cd "$work" && sha256sum polyseat-board polyseat-board.licenses.txt polyseat-board.version > SHA256SUMS)
mv -f -- "$work/polyseat-board" "$work/polyseat-board.version" "$work/polyseat-board.licenses.txt" "$work/SHA256SUMS" "$out/"
cat "$out/SHA256SUMS"
