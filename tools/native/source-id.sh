#!/usr/bin/env bash
# No arguments selects the workspace. Only --build may write or invoke Cargo.
set -euo pipefail
export LC_ALL=C
here=$(dirname "$(realpath -- "$0")")
backend=$(realpath -s -- "$here/../../backend")
store="$backend/.native"
cd "$here/source-id"
# Bootstrap without a mutable 'current' binary. This key names the tool itself, not a product build.
tool_id() {
  local digest
  digest=$(/usr/bin/sha256sum -- Cargo.toml Cargo.lock src/main.rs | /usr/bin/sha256sum)
  printf '%s\n' "${digest%% *}"
}
[[ $# == 0 || ( $# == 1 && ( $1 == --queue || $1 == --build || $1 == --tool-id ) ) ]] || exit 2
key=$(tool_id)
if [[ ${1:-} == --tool-id ]]; then
  printf '%s\n' "$key"
  exit 0
fi
at="$store/${key:0:16}"
program="$at/velody-source-id"
if [[ -L $backend || -L $store || -L $at ]]; then
  echo 'A native build folder is linked.' >&2
  exit 1
fi
if [[ ${1:-} == --build && ! -e $at ]]; then
  cargo build --release --locked --target-dir target --bin velody-source-id
  mkdir -p -- "$store"
  tmp=$(mktemp -d "$store/.source-id.XXXXXXXX")
  trap 'rm -rf -- "$tmp"' EXIT
  install -m 0755 -- target/release/velody-source-id "$tmp/velody-source-id"
  after=$(tool_id)
  [[ $key == "$after" && -s $tmp/velody-source-id ]]
  /usr/bin/sync -- "$tmp/velody-source-id" "$tmp"
  mv -nT -- "$tmp" "$at" || [[ -d $at ]]
  /usr/bin/sync -- "$store" "$backend"
fi
if [[ -L $at || -L $program || ! -f $program || ! -s $program || ! -x $program ]]; then
  echo "$program is not built; run tools/native/build.sh" >&2
  exit 1
fi
if [[ ${1:-} == --build ]]; then exit 0; fi
folder="$backend/native"
if [[ ${1:-} == --queue ]]; then folder="$backend/queue"; fi
[[ ! -L $folder && ! -L $folder/Cargo.toml && -f $folder/Cargo.toml ]]
id=$("$program" "$folder")
if [[ ! $id =~ ^[0-9a-f]{64}$ ]]; then
  echo 'velody-source-id did not give a source ID' >&2
  exit 1
fi
printf '%s\n' "$id"
