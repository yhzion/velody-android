#!/usr/bin/env bash
# bash tools/stage/depth/build.sh DEPTH_PYTHON NEW_DIRECTORY
# Pass the absolute output directory as VELODY_DEPTH_TORCH_DIR to velody-eyes depth.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
python=${1:?path to the depth interpreter}
out=${2:?fresh output directory}
[[ ! -e $out && ! -L $out ]]
export CUDA_VISIBLE_DEVICES= HF_HUB_OFFLINE=1 TRANSFORMERS_OFFLINE=1
torch=$("$python" -IB -c 'import torch, pathlib; print(pathlib.Path(torch.__file__).parent)')
abi=$("$python" -IB -c 'import torch; print(int(torch.compiled_with_cxx11_abi()))')
tmp=$(mktemp -d -- "${out}.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
"${CXX:-g++}" -std=c++20 -shared -fPIC -O2 -fvisibility=hidden -Wall -Wextra -Wl,-z,defs \
  -D_GLIBCXX_USE_CXX11_ABI="$abi" -isystem "$torch/include" -isystem "$torch/include/torch/csrc/api/include" \
  "$here/../../../backend/native/velody-eyes/shim/depth.cpp" -L"$torch/lib" -Wl,-rpath,"$torch/lib" \
  -ltorch_cpu -lc10 -o "$tmp/libvelody_depth.so"
"$python" -IB "$here/export.py" "$tmp"
mv -nT -- "$tmp" "$out"
[[ ! -d $tmp ]]
