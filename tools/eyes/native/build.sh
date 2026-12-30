#!/usr/bin/env bash
# bash tools/eyes/native/build.sh EYES_PYTHON NEW_DIRECTORY [DEVICE]
# DEVICE is cpu, or a card such as cuda:1; velody-eyes looks for that one in the folder of its name inside the processor's.
# Export from the pinned offline cache. Only libtorch, the lanes' ONNX file and the resulting directory are used by velody-eyes road.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
python=${1:?path to the eyes interpreter}
out=${2:?fresh output directory}
[[ ! -e $out && ! -L $out ]]
device=${3:-cpu} card=()
if [[ $device == cpu ]]; then
  export CUDA_VISIBLE_DEVICES=
else
  # The kernels of the card register themselves when their library is loaded; nothing here calls one by name.
  card=(-Wl,--no-as-needed -ltorch_cuda -lc10_cuda)
fi
export HF_HUB_OFFLINE=1 TRANSFORMERS_OFFLINE=1
torch=$("$python" -IB -c 'import torch, pathlib; print(pathlib.Path(torch.__file__).parent)')
abi=$("$python" -IB -c 'import torch; print(int(torch.compiled_with_cxx11_abi()))')
tmp=$(mktemp -d -- "${out}.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
"${CXX:-g++}" -std=c++20 -shared -fPIC -O2 -fvisibility=hidden -Wall -Wextra -Wl,-z,defs \
  -D_GLIBCXX_USE_CXX11_ABI="$abi" -isystem "$torch/include" -isystem "$torch/include/torch/csrc/api/include" \
  "$here/../../../backend/native/velody-eyes/shim/road.cpp" -L"$torch/lib" -Wl,-rpath,"$torch/lib" \
  "${card[@]}" -ltorch_cpu -lc10 -o "$tmp/libvelody_road.so"
"$python" -IB "$here/export.py" "$tmp" "$device"
mv -nT -- "$tmp" "$out"
[[ ! -d $tmp ]]
