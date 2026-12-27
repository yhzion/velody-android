#!/usr/bin/env bash
# Build in the tree's Cargo target directory. Never replace an installed module: it may be mapped by a running service.
set -euo pipefail
if ! command -v cargo >/dev/null; then
  echo 'Install Rust with rustup (https://rustup.rs/) and put cargo on PATH, then run tools/native/build.sh.' >&2
  exit 1
fi
here="$(cd "$(dirname "$(realpath -- "$0")")/../.." && pwd)"
loader="$here/backend/velody_native.py"
export CARGO_BUILD_JOBS=6
VELODY_SOURCE_ID="$(python3 "$loader")"
export VELODY_SOURCE_ID

at="$here/backend/.native/${VELODY_SOURCE_ID:0:16}"
dest="$at/velody_native.abi3.so"
bridge="$at/velody-bridge"
mkdir -p "$at"
/usr/bin/find "$here/backend/.native" -ignore_readdir_race -mindepth 2 -maxdepth 2 -type f \( -name '.velody_native.????????.so' -o -name '.velody-bridge.????????.bin' \) ! -newermt '1 hour ago' -delete

cd "$here/backend/native"
cargo build --release --locked --target-dir target

tmp= bin=
trap '[[ -z "$tmp" ]] || rm -f -- "$tmp"; [[ -z "$bin" ]] || rm -f -- "$bin"' EXIT
trap 'exit 1' HUP INT TERM
tmp="$(mktemp --suffix=.so "$at/.velody_native.XXXXXXXX")"
bin="$(mktemp --suffix=.bin "$at/.velody-bridge.XXXXXXXX")"
install -m 0644 -- target/release/libvelody_native.so "$tmp"
install -m 0755 -- target/release/velody-bridge "$bin"
after="$(python3 "$loader")"
built_id="$(python3 "$loader" "$tmp")"
if [[ "$after" != "$VELODY_SOURCE_ID" || "$built_id" != "$VELODY_SOURCE_ID" ]]; then
  echo 'Native sources changed during the build; run tools/native/build.sh again.' >&2
  exit 1
fi

fsync() {
  python3 -c 'import os, sys; fd = os.open(sys.argv[1], os.O_RDONLY); os.fsync(fd); os.close(fd)' "$1"
}
fsync "$tmp"
fsync "$bin"
# A competing build may have published this ID already; some versions of mv return 1 on that skip.
mv -nT -- "$tmp" "$dest" || [[ -f "$dest" ]]
mv -nT -- "$bin" "$bridge" || [[ -x "$bridge" ]]
fsync "$at"
fsync "$at/.."
fsync "$at/../.."
