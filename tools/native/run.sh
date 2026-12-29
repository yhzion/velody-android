#!/usr/bin/env bash
# Start a program of the native workspace as it was built for these sources: tools/native/run.sh PROGRAM [ARG ...]. Never builds:
# tools/native/build.sh does. Works from any folder, as the unit starts it.
set -euo pipefail
resolve=false
if [[ ${1:-} == --path ]]; then
  resolve=true
  shift
  [[ $# == 1 ]] || exit 2
fi
if [[ $# -eq 0 ]]; then
  echo 'usage: tools/native/run.sh PROGRAM [ARG ...] | --path PROGRAM' >&2
  exit 2
fi
if [[ ! $1 =~ ^[a-zA-Z0-9][a-zA-Z0-9_-]*$ ]]; then
  echo 'tools/native/run.sh: invalid program name' >&2
  exit 1
fi
here="$(cd "$(dirname "$(realpath -- "$0")")/../.." && pwd)"
args=()
if [[ "$1" == velody-queue ]]; then
  args=(--queue)
fi
id=$("$here/tools/native/source-id.sh" "${args[@]}")
at="$here/backend/.native/${id:0:16}"
program="$at/$1"
shift
if [[ -L $at || -L $program || ! -f $program || ! -s $program || ! -x $program ]]; then
  echo "$program is not built; run tools/native/build.sh" >&2
  exit 1
fi
if [[ $resolve == true ]]; then
  printf '%s\n' "$program"
  exit 0
fi
exec "$program" "$@"
