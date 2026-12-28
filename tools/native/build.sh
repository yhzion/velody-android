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
/usr/bin/find "$here/backend/.native" -ignore_readdir_race -mindepth 1 -maxdepth 1 -type d -name '.queue.????????' ! -newermt '1 hour ago' -exec rm -rf -- {} +

cd "$here/backend/native"
cargo build --release --locked --target-dir target

tmp= bin= queue_tmp=
trap '[[ -z "$tmp" ]] || rm -f -- "$tmp"; [[ -z "$bin" ]] || rm -f -- "$bin"; [[ -z "$queue_tmp" ]] || rm -rf -- "$queue_tmp"' EXIT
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

if [[ -f "$here/backend/queue/Cargo.toml" ]]; then
  queue_id="$(python3 "$loader" --queue)"
  queue_at="$here/backend/.native/${queue_id:0:16}"
  cd "$here/backend/queue"
  cargo build --release --locked --target-dir target
  queue_tmp="$(mktemp -d "$here/backend/.native/.queue.XXXXXXXX")"
  install -m 0755 -- target/release/velody-queue "$queue_tmp/velody-queue"
  if [[ "$(python3 "$loader" --queue)" != "$queue_id" ]]; then
    echo 'Queue sources changed during the build; run tools/native/build.sh again.' >&2
    exit 1
  fi
  fsync "$queue_tmp/velody-queue"
  fsync "$queue_tmp"
  mv -nT -- "$queue_tmp" "$queue_at" || [[ -x "$queue_at/velody-queue" ]]
  [[ ! -L "$queue_at" && ! -L "$queue_at/velody-queue" && -s "$queue_at/velody-queue" && -x "$queue_at/velody-queue" ]]
fi

fsync "$tmp"
fsync "$bin"
# A competing build may have published this ID already; some versions of mv return 1 on that skip.
mv -nT -- "$tmp" "$dest" || [[ -f "$dest" ]]
mv -nT -- "$bin" "$bridge" || [[ -x "$bridge" ]]
fsync "$at"
fsync "$at/.."
fsync "$at/../.."
