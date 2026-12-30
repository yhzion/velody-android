#!/usr/bin/env bash
# Never replace an installed build. A service may still have it mapped.
set -euo pipefail
if ! command -v cargo >/dev/null; then
  echo 'Install Rust with rustup (https://rustup.rs/) and put cargo on PATH, then run tools/native/build.sh.' >&2
  exit 1
fi
here=$(dirname "$(realpath -- "$0")")
backend=$(realpath -s -- "$here/../../backend")
store="$backend/.native"
loader="$backend/velody_native.py"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-6}
"$here/source-id.sh" --build
VELODY_SOURCE_ID=$("$here/source-id.sh")
export VELODY_SOURCE_ID
queue_id=
if [[ -e $backend/queue/Cargo.toml || -L $backend/queue/Cargo.toml ]]; then
  queue_id=$("$here/source-id.sh" --queue)
fi
[[ ! -L $loader && ! -L $store && ! -L $backend ]]
tmp=$(mktemp -d "$store/.build.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
/usr/bin/find "$store" -ignore_readdir_race -mindepth 1 -maxdepth 1 -type d \( -name '.build.????????' -o -name '.source-id.????????' -o -name '.queue.????????' \) ! -newermt '1 hour ago' -exec rm -rf -- {} +

check_module() {
  local built_id
  built_id=$(python3 "$loader" "$1")
  if [[ $built_id != "$VELODY_SOURCE_ID" ]]; then
    echo 'The native module has a different source ID.' >&2
    exit 1
  fi
}

publish() {
  local from=$1 at="$store/${2:0:16}" file name
  [[ ! -L $at ]]
  for file in "$from"/*; do [[ -s $file && -f $file ]]; done
  /usr/bin/sync -- "$from"/* "$from"
  mv -nT -- "$from" "$at" || [[ -d $at ]]
  # A competing build may have won the rename. Never replace or accept a broken one.
  if [[ -d $from ]]; then
    [[ ! -L $at ]]
    for file in "$from"/*; do
      name="$at/${file##*/}"
      [[ ! -L $name && -f $name && -s $name ]]
      if [[ -x $file ]]; then [[ -x $name ]]; else check_module "$name"; fi
    done
  fi
  /usr/bin/sync -- "$store" "$backend"
}

cd "$backend/native"
cargo build --release --locked --target-dir target
mkdir "$tmp/native"
install -m 0755 -- target/release/velody-bridge "$tmp/native/velody-bridge"
install -m 0755 -- target/release/velody-work "$tmp/native/velody-work"
install -m 0755 -- target/release/velody-gateway "$tmp/native/velody-gateway"
install -m 0755 -- target/release/velody-stage "$tmp/native/velody-stage"
install -m 0755 -- target/release/velody-eyes "$tmp/native/velody-eyes"
# Deployment identifies native programs by their workspace member, not their Cargo bin target.
install -m 0755 -- target/release/velody-stt "$tmp/native/velody-ears"
if [[ -f $loader ]]; then
  install -m 0644 -- target/release/libvelody_native.so "$tmp/native/velody_native.abi3.so"
  check_module "$tmp/native/velody_native.abi3.so"
fi
if [[ -n $queue_id ]]; then
  cd "$backend/queue"
  VELODY_SOURCE_ID="$queue_id" cargo build --release --locked --target-dir target
  mkdir "$tmp/queue"
  install -m 0755 -- target/release/velody-queue "$tmp/queue/velody-queue"
  after=$("$here/source-id.sh" --queue)
  if [[ $after != "$queue_id" ]]; then
    echo 'Queue sources changed during the build; run tools/native/build.sh again.' >&2
    exit 1
  fi
fi
after=$("$here/source-id.sh")
if [[ $after != "$VELODY_SOURCE_ID" ]]; then
  echo 'Native sources changed during the build; run tools/native/build.sh again.' >&2
  exit 1
fi
if [[ -n $queue_id ]]; then publish "$tmp/queue" "$queue_id"; fi
publish "$tmp/native" "$VELODY_SOURCE_ID"
