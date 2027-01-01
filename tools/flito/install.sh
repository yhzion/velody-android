#!/usr/bin/env bash
# FLiTo (Apple): the optional quick first stage of Velody's 3D from one picture. Not part of any other install.
#
# LICENSE: the FLiTo code and weights are an "Apple Machine Learning Research Model", licensed for research purposes only:
# non-commercial scientific research and academic development. They may not be used for commercial exploitation, product
# development or in a commercial product or service. This script downloads them onto this machine; nothing of Apple's is
# committed to this repository. Run it only when that use is intended:
#   FLITO_LICENSE=accept bash tools/flito/install.sh
# Then, to turn it on (not done here):
#   systemctl --user enable --now velody-flito
#   systemctl --user edit velody-stage   # add: Environment=VELODY_FLITO_URL=http://127.0.0.1:8190 ; then restart velody-stage
# Safe to run again. Needs pixi 0.82.0 and an NVIDIA GPU with CUDA 12.8 drivers.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

if [ "${FLITO_LICENSE:-}" != accept ]; then
  cat >&2 <<'NOTICE'
FLiTo is an Apple Machine Learning Research Model: research purposes only (non-commercial scientific research and
academic development). No commercial exploitation, product development, or use in a commercial product or service.
To accept these terms and install it, run: FLITO_LICENSE=accept bash tools/flito/install.sh
NOTICE
  exit 1
fi

repo_url="https://github.com/apple-aiml-research/ml-flito.git"
commit="8772dd06d13565bfa4b40aa44fa67fe4cfc8a98e"   # ml-flito, pinned
hf_revision="c672b01568d2541820e26509a7b577bf3607c27d"   # apple/FLiTo v1.0 checkpoints, pinned
arch="${FLITO_CUDA_ARCH:-12.0}"   # the compute capability of the GPU (RTX PRO 6000 Blackwell: 12.0)
root="${FLITO_HOME:-$HOME/llms/flito}"
units="$HOME/.config/systemd/user"

command -v pixi >/dev/null || { echo "pixi 0.82.0 is needed: https://pixi.sh" >&2; exit 1; }
command -v uvx >/dev/null || { echo "uv is needed (uvx fetches the Hugging Face CLI)" >&2; exit 1; }

mkdir -p "$root"
[ -d "$root/ml-flito/.git" ] || git clone "$repo_url" "$root/ml-flito"
cd "$root/ml-flito"
git fetch -q origin
git checkout -q "$commit"
git submodule update --init --depth 1 third_party/TRELLIS
git -C third_party/TRELLIS submodule update --init --depth 1 trellis/representations/mesh/flexicubes
sed -i "s/^TORCH_CUDA_ARCH_LIST = .*/TORCH_CUDA_ARCH_LIST = \"$arch\"/" pyproject.toml

export CUDA_VISIBLE_DEVICES=0 MAX_JOBS="${MAX_JOBS:-8}" NVCC_THREADS=1
pixi install -e infer --locked
run() { pixi run --as-is -e infer "$@"; }
run setup_spz
run pip install xformers==v0.0.33.post2 --no-build-isolation
run pip install "git+https://github.com/facebookresearch/pytorch3d.git@590f1630a5c83e053d7f34af2b2c0b4cb3794282" --no-build-isolation
run pip install open3d==0.20.0 --no-build-isolation
run setup_trellis

for file in flito_1step.ckpt flito_4step_dmdinit.ckpt lito_new_ft_voxel.ckpt; do
  uvx --from huggingface_hub hf download apple/FLiTo "$file" --revision "$hf_revision"
done

mkdir -p "$units"
sed "s#%h/llms/flito#$root#g" "$here/velody-flito.service" > "$units/velody-flito.service"   # the unit follows FLITO_HOME
systemctl --user daemon-reload
echo "Installed. Not started. See the header of tools/flito/install.sh to turn it on."
