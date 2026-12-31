#!/usr/bin/env bash
# bash tools/podcast/native/build.sh TTS_PYTHON NEW_DIRECTORY
# Export from the offline cache, for the first card that CUDA_VISIBLE_DEVICES shows. Only libtorch and the resulting directory are used by
# velody-eyes voices.
set -euo pipefail
# The kernels of the card register themselves when their library is loaded; nothing calls one by name.
here=$(cd "$(dirname "$0")" && pwd)
python=${1:?path to the interpreter of the TTS server}
out=${2:?fresh output directory}
[[ ! -e $out && ! -L $out ]]
export HF_HUB_OFFLINE=1 TRANSFORMERS_OFFLINE=1 TOKENIZERS_PARALLELISM=false
torch=$("$python" -IB -c 'import torch, pathlib; print(pathlib.Path(torch.__file__).parent)')
abi=$("$python" -IB -c 'import torch; print(int(torch.compiled_with_cxx11_abi()))')
tmp=$(mktemp -d -- "${out}.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
"${CXX:-g++}" -std=c++20 -shared -fPIC -O2 -fvisibility=hidden -Wall -Wextra -Wl,-z,defs \
  -D_GLIBCXX_USE_CXX11_ABI="$abi" -isystem "$torch/include" -isystem "$torch/include/torch/csrc/api/include" \
  "$here/../../../backend/native/velody-eyes/shim/voices.cpp" -L"$torch/lib" -Wl,-rpath,"$torch/lib" \
  -Wl,--no-as-needed -ltorch_cuda -lc10_cuda -ltorch_cpu -lc10 -o "$tmp/libvelody_voices.so"
"$python" -IB "$here/export.py" "$tmp"
mv -nT -- "$tmp" "$out"
[[ ! -d $tmp ]]
