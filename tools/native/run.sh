#!/usr/bin/env bash
# Start a program of the native workspace as it was built for these sources: tools/native/run.sh PROGRAM [ARG ...]. Never builds:
# tools/native/build.sh does. Works from any folder, as the unit starts it.
set -euo pipefail
if [[ $# -eq 0 ]]; then
  echo 'usage: tools/native/run.sh PROGRAM [ARG ...]' >&2
  exit 2
fi
if [[ -z "$1" || "$1" == .* || "$1" == */* ]]; then
  echo 'tools/native/run.sh: invalid program name' >&2
  exit 1
fi
here="$(cd "$(dirname "$(realpath -- "$0")")/../.." && pwd)"
# The loader alone computes the source ID from the workspace inputs and the member sources: the folder named by its first 16 characters holds the programs.
args=()
if [[ "$1" == velody-queue ]]; then
  args=(--queue)
fi
id="$(python3 "$here/backend/velody_native.py" "${args[@]}")" || exit 1
program="$here/backend/.native/${id:0:16}/$1"
shift
if [[ ! -x "$program" ]]; then
  echo "$program is not built; run tools/native/build.sh" >&2
  exit 1
fi
exec "$program" "$@"
