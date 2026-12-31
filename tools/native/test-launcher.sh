#!/usr/bin/env bash
# Compile just the source-ID tool. All other Cargo products and the Python extension are fixtures.
set -euo pipefail
scripts=$(dirname "$(realpath -- "$0")")
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
root="$tmp/target/check out"
tools="$root/tools/native"
backend="$root/backend"
store="$backend/.native"
mkdir -p bin "$tools/source-id" "$backend/native/velody-bridge/src" "$backend/native/velody-eyes/src" "$backend/queue/src"
mkdir -p "$backend/native/velody-ears/src/bin"
cp "$scripts"/{run,build,source-id}.sh "$tools/"
cp -r "$scripts/source-id"/{Cargo.toml,Cargo.lock,src} "$tools/source-id/"
printf '[workspace]\nmembers=["velody-bridge", "velody-eyes", "velody-ears"]\n' > "$backend/native/Cargo.toml"
printf '[package]\nname="velody-ears"\n' > "$backend/native/velody-ears/Cargo.toml"
printf '[package]\nname="velody-eyes"\n' > "$backend/native/velody-eyes/Cargo.toml"
printf '[package]\nname="velody-bridge"\n' > "$backend/native/velody-bridge/Cargo.toml"
printf '[package]\nname="velody-queue"\n' > "$backend/queue/Cargo.toml"
source_file="$backend/native/velody-bridge/src/main.rs"
printf 'fn main() {}\n' > "$source_file"
cp "$source_file" "$backend/native/velody-eyes/src/main.rs"
cp "$source_file" "$backend/native/velody-ears/src/bin/velody-stt.rs"
cp "$source_file" "$backend/queue/src/main.rs"
export REAL_CARGO="$(command -v cargo)" LOG="$tmp/log" RAN="$tmp/ran"
cat > bin/cargo <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf 'cargo\n' >> "$LOG"
if [[ "$PWD" == */tools/native/source-id ]]; then exec "$REAL_CARGO" "$@"; fi
mkdir -p target/release
case "$PWD" in
  */backend/native)
    printf '%s\n' "${MODULE_ID:-$VELODY_SOURCE_ID}" > target/release/libvelody_native.so
    name=velody-bridge ;;
  */backend/queue) name=velody-queue ;;
  *) exit 96 ;;
esac
cat > "target/release/$name" <<'PROGRAM'
#!/usr/bin/env bash
printf '%s\0' "$PWD" "$0" "$@" > "$RAN"
exit 37
PROGRAM
if [[ $name == velody-bridge ]]; then
  for also in velody-work velody-gateway velody-stage velody-stt; do cp "target/release/$name" "target/release/$also"; done
  # A renamed copy of another executable must not pass for the classifier.
  cat > target/release/velody-eyes <<'PROGRAM'
#!/usr/bin/env bash
[[ $# == 1 && $1 == palate ]] || exit 98
printf '%s\0' "$PWD" "$0" "$@" > "$RAN"
printf '{"ready":true}\n'
exit 37
PROGRAM
fi
if [[ ${CHANGE:-} == "$name" ]]; then printf '// changed\n' >> "${CHANGE_FILE:?}"; fi
SH
cat > bin/python3 <<'SH'
#!/usr/bin/env bash
set -eu
printf 'python\n' >> "$LOG"
[[ $# == 2 && $1 == */backend/velody_native.py && $2 == *.so ]] || exit 97
cat -- "$2"
SH
chmod +x bin/*
export PATH="$tmp/bin:$PATH"

refuse() {
  rm -f "$RAN"
  local status=0
  "$@" > out 2> err || status=$?
  if [[ $status == 0 || -e $RAN ]]; then echo "unexpected success: $*" >&2; exit 1; fi
}
launch() {
  local expected=$1 name=$2 status=0
  shift 2
  rm -f "$RAN"
  "$tools/run.sh" "$name" "$@" || status=$?
  [[ $status == 37 ]]
  printf '%s\0' "$PWD" "$expected" "$@" | cmp - "$RAN"
}

refuse "$tools/run.sh" velody-bridge
[[ ! -e $LOG && ! -e $store ]]
"$tools/build.sh"
! grep -q python "$LOG" || exit 1
# Simulate a staged install. Cargo's target and the original working directory are not available.
mv "$tools/source-id/target" compiler
cli="$tmp/compiler/release/velody-source-id"
id=$("$cli" "$backend/native")
queue=$("$cli" "$backend/queue")
[[ $id != "$queue" && $("$tools/source-id.sh") == "$id" && $("$tools/source-id.sh" --queue) == "$queue" ]]
at="$store/${id:0:16}"
bridge="$at/velody-bridge"
worker="$at/velody-work"
eyes="$at/velody-eyes"
speech="$at/velody-ears"
job="$store/${queue:0:16}/velody-queue"
: > "$LOG"
launch "$bridge" velody-bridge 'a b' '' '*' --queue $'one\ntwo'
launch "$worker" velody-work dev-review 'the words' 'a tree' abc 'the findings'
launch "$worker" velody-work model-scout find 'some task' --most 2
launch "$at/velody-gateway" velody-gateway
launch "$at/velody-stage" velody-stage
launch "$eyes" velody-eyes palate > handshake
grep -Fxq '{"ready":true}' handshake
[[ $("$tools/run.sh" --path velody-eyes) == "$eyes" ]]
mv "$eyes" saved
refuse "$tools/run.sh" velody-eyes palate
refuse "$tools/run.sh" --path velody-eyes
mv saved "$eyes"
launch "$speech" velody-ears 127.0.0.1 26310
[[ $("$tools/run.sh" --path velody-ears) == "$speech" ]]
mv "$speech" saved
refuse "$tools/run.sh" velody-ears
mv saved "$speech"
[[ $("$tools/run.sh" --path velody-work) == "$worker" ]]
refuse "$tools/run.sh" --path velody-work podcast
mv "$worker" saved
refuse "$tools/run.sh" velody-work dev-review
refuse "$tools/run.sh" --path velody-work
mv saved "$worker"
launch "$job" velody-queue --port 123
refuse "$tools/run.sh"
for bad in '' .hidden ../velody-bridge a/b --build 'a b'; do
  refuse "$tools/run.sh" "$bad"
  grep -q 'invalid program name' err
done
refuse "$tools/run.sh" velody-missing
mv "$bridge" saved
refuse "$tools/run.sh" velody-bridge
ln -s "$tmp/saved" "$bridge"
refuse "$tools/run.sh" velody-bridge
mv -T saved "$bridge"
mv "$at" saved
ln -s "$tmp/saved" "$at"
refuse "$tools/run.sh" velody-bridge
rm "$at"
mv saved "$at"
helper="$store/$("$tools/source-id.sh" --tool-id | cut -c1-16)/velody-source-id"
mv "$helper" saved
refuse "$tools/run.sh" velody-bridge
for bad in '' "${id:0:63}" "${id}0" "${id^^}" "${id:0:16}wrong"; do
  printf '#!/bin/sh\necho "%s"\n' "$bad" > "$helper"
  chmod +x "$helper"
  refuse "$tools/run.sh" velody-bridge
done
mv -T saved "$helper"
cp "$source_file" original
printf '// changed after build\n' >> "$source_file"
refuse "$tools/run.sh" velody-bridge
refuse "$tools/run.sh" --path velody-work
launch "$job" velody-queue
cp original "$source_file"
printf '// changed classifier\n' >> "$backend/native/velody-eyes/src/main.rs"
refuse "$tools/run.sh" velody-stage
refuse "$tools/run.sh" velody-eyes palate
cp original "$backend/native/velody-eyes/src/main.rs"
printf '// changed recognizer\n' >> "$backend/native/velody-ears/src/bin/velody-stt.rs"
refuse "$tools/run.sh" velody-ears
cp original "$backend/native/velody-ears/src/bin/velody-stt.rs"
printf '// changed after build\n' >> "$backend/queue/src/main.rs"
refuse "$tools/run.sh" velody-queue
launch "$bridge" velody-bridge
cp original "$backend/queue/src/main.rs"
cp "$tools/source-id/src/main.rs" saved
printf '// changed tool\n' >> "$tools/source-id/src/main.rs"
refuse "$tools/run.sh" velody-bridge
mv saved "$tools/source-id/src/main.rs"
[[ ! -s $LOG ]]

before=$(stat -c %i "$bridge" "$job" "$helper" "$worker" "$eyes" "$speech")
"$tools/build.sh"
[[ $(stat -c %i "$bridge" "$job" "$helper" "$worker" "$eyes" "$speech") == "$before" ]]
for required in "$worker" "$eyes" "$speech"; do
  mv "$required" saved
  refuse "$tools/build.sh"
  [[ ! -e $required ]]
  mv saved "$required"
done
mv "$at" saved
ln -s "$tmp/saved" "$at"
refuse "$tools/build.sh"
[[ -L $at ]]
rm "$at"
mv saved "$at"
printf '// new build\n' >> "$source_file"
new=$("$cli" "$backend/native")
CHANGE=velody-queue CHANGE_FILE="$source_file" refuse "$tools/build.sh"
[[ ! -e $store/${new:0:16} ]]
printf '// queue build\n' >> "$backend/queue/src/main.rs"
new_queue=$("$cli" "$backend/queue")
CHANGE=velody-queue CHANGE_FILE="$backend/queue/src/main.rs" refuse "$tools/build.sh"
[[ ! -e $store/${new_queue:0:16} ]]
[[ $(grep -c python "$LOG" || :) == 0 ]]
# A tree with a Python service must still prove the module's embedded ID.
touch "$backend/velody_native.py"
new=$("$cli" "$backend/native")
MODULE_ID="$id" refuse "$tools/build.sh"
[[ ! -e $store/${new:0:16} ]]
"$tools/build.sh"
[[ $(cat "$store/${new:0:16}/velody_native.abi3.so") == "$new" ]]
grep -q python "$LOG"
printf 'launcher OK, workspace %s, queue %s\n' "$id" "$queue"
