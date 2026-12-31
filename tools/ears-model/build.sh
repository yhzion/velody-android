#!/usr/bin/env bash
# bash tools/ears-model/build.sh EAR_PYTHON NATIVE_DIR
# With VELODY_EAR_CARD=1 for graphs that export.py traced with --cuda.
# Use the torch wheel's headers and libraries. Neither Python nor libtorch_python runs in the listener.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
python=${1:?path to the ear interpreter}
out=${2:?native library directory}
torch=$("$python" -IB -c 'import torch, pathlib; print(pathlib.Path(torch.__file__).parent)')
abi=$("$python" -IB -c 'import torch; print(int(torch.compiled_with_cxx11_abi()))')
mkdir -p "$out"
card=()
# The kernels of the card register themselves when their library is loaded; nothing here calls one by name.
[[ ${VELODY_EAR_CARD:-} != 1 ]] || card=(-Wl,--no-as-needed -ltorch_cuda -lc10_cuda)
made=$(mktemp "$out/.libvelody_align.XXXXXXXX")
trap 'rm -f -- "$made"' EXIT
"${CXX:-g++}" -std=c++20 -shared -fPIC -O2 -fvisibility=hidden -Wall -Wextra -Wl,-z,defs \
  -D_GLIBCXX_USE_CXX11_ABI="$abi" -isystem "$torch/include" -isystem "$torch/include/torch/csrc/api/include" \
  "$here/../../backend/native/velody-align/shim/align.cpp" -L"$torch/lib" -Wl,-rpath,"$torch/lib" \
  "${card[@]}" -ltorch_cpu -lc10 -o "$made"
chmod 0755 "$made"
mv -f -- "$made" "$out/libvelody_align.so"
