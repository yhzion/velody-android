#!/usr/bin/env bash
# The native libraries of velody-ears, built once per machine against the very model runtimes of the Python environments, and
# what the programs need beside the weights. `tools/ears/build.sh [part...]`; without a part, all of them. Safe to run again.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
shim="$root/backend/native/velody-ears/shim"
out="${VELODY_EARS_NATIVE:-$HOME/.local/share/velody/native/ears}"
command -v g++ >/dev/null || { echo 'g++ is missing (apt install g++)' >&2; exit 1; }
mkdir -p "$out"

# compile NAME ARGS...: $out/libNAME.so from the sources and flags given. A library that a service has loaded is never written
# into: the new one takes its name.
compile() {
  local name="$1" made
  shift
  made="$(mktemp "$out/.lib$name.XXXXXXXX")"
  if ! g++ -shared -fPIC -O3 -fvisibility=hidden -Wall -Wextra "$@" -o "$made"; then
    rm -f -- "$made"
    return 1
  fi
  chmod 0755 "$made"
  mv -f -- "$made" "$out/lib$name.so"
}

parts=("$@")
if [[ ${#parts[@]} -eq 0 ]]; then
  for file in "$here"/*.part.sh; do parts+=("$(basename "$file" .part.sh)"); done
fi
for part in "${parts[@]}"; do
  # shellcheck source=/dev/null
  source "$here/$part.part.sh"
done
