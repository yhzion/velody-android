#!/usr/bin/env bash
# bash tools/stage/vectors/native/build.sh VECTORS_PYTHON NEW_DIRECTORY
# Export from the offline cache, for the first card that CUDA_VISIBLE_DEVICES shows. Only libtorch and the resulting directory are used by
# velody-eyes vectors.
set -euo pipefail
# The kernels of the card register themselves when their library is loaded; nothing calls one by name.
here=$(cd "$(dirname "$0")" && pwd)
python=${1:?path to the vectors interpreter}
out=${2:?fresh output directory}
[[ ! -e $out && ! -L $out ]]
export HF_HUB_OFFLINE=1 TRANSFORMERS_OFFLINE=1 TOKENIZERS_PARALLELISM=false
torch=$("$python" -IB -c 'import torch, pathlib; print(pathlib.Path(torch.__file__).parent)')
abi=$("$python" -IB -c 'import torch; print(int(torch.compiled_with_cxx11_abi()))')
tmp=$(mktemp -d -- "${out}.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
"${CXX:-g++}" -std=c++20 -shared -fPIC -O2 -fvisibility=hidden -Wall -Wextra -Wl,-z,defs \
  -D_GLIBCXX_USE_CXX11_ABI="$abi" -isystem "$torch/include" -isystem "$torch/include/torch/csrc/api/include" \
  "$here/../../../../backend/native/velody-eyes/shim/vectors.cpp" -L"$torch/lib" -Wl,-rpath,"$torch/lib" \
  -Wl,--no-as-needed -ltorch_cuda -lc10_cuda -ltorch_cpu -lc10 -o "$tmp/libvelody_vectors.so"
"$python" -IB "$here/export.py" "$tmp"
mv -nT -- "$tmp" "$out"
[[ ! -d $tmp ]]
