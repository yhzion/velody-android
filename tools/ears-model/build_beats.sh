#!/usr/bin/env bash
# bash tools/ears-model/build_beats.sh EAR_PYTHON SOXR_INCLUDE LIBSOXR_A NATIVE_DIR
# With VELODY_EAR_CARD=1 for graphs that export_beats.py traced with --cuda.
# Use the same libsoxr revision as the python-soxr wheel (1.2.0: 0.1.3-28-g88eeb1a), built with PIC.
# export_beats.py writes the two checked graphs to the same directory.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
python=${1:?path to the ear interpreter}
headers=${2:?directory containing soxr.h}
soxr=${3:?path to the static libsoxr archive}
out=${4:?native library directory}
[[ -f "$headers/soxr.h" && -f "$soxr" ]]
export CUDA_VISIBLE_DEVICES=  # only asks where torch lies
torch=$("$python" -IB -c 'import torch, pathlib; print(pathlib.Path(torch.__file__).parent)')
abi=$("$python" -IB -c 'import torch; print(int(torch.compiled_with_cxx11_abi()))')
mkdir -p "$out"
card=()
# The kernels of the card register themselves when their library is loaded; nothing here calls one by name.
[[ ${VELODY_EAR_CARD:-} != 1 ]] || card=(-Wl,--no-as-needed -ltorch_cuda -lc10_cuda)
made=$(mktemp "$out/.libvelody_beats.XXXXXXXX")
trap 'rm -f -- "$made"' EXIT
"${CXX:-g++}" -std=c++20 -shared -fPIC -O2 -fvisibility=hidden -Wall -Wextra -Wl,-z,defs \
  -D_GLIBCXX_USE_CXX11_ABI="$abi" -isystem "$torch/include" -isystem "$torch/include/torch/csrc/api/include" \
  -isystem "$headers" "$here/../../backend/native/velody-align/shim/beats.cpp" "$soxr" \
  -L"$torch/lib" -Wl,-rpath,"$torch/lib" "${card[@]}" -ltorch_cpu -lc10 -o "$made"
chmod 0755 "$made"
mv -f -- "$made" "$out/libvelody_beats.so"
