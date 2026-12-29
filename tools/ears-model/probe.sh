#!/usr/bin/env bash
# Run inside the seal: bash tools/ears-model/probe.sh EAR_PYTHON DEMUCS_TRACE [MMS_CHECKPOINT]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d "${TMPDIR:?}/align.XXXXXXXX")
export TORCH_HOME="$work/torch" ALIGN_PROBE="$work/native" CARGO_TARGET_DIR="$work/target"
export CUDA_VISIBLE_DEVICES= CARGO_NET_OFFLINE=true OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1
mkdir -p "$TORCH_HOME" "$ALIGN_PROBE" "$work/crate"
cp -R "$root"/backend/native/{velody-align,clippy.toml,rustfmt.toml} "$work/crate/"
sed 's/^members = .*/members = ["velody-align"]/' "$root/backend/native/Cargo.toml" > "$work/crate/Cargo.toml"
(
  cd "$work/crate"
  cargo fmt --check -p velody-align
  cargo clippy --offline -p velody-align --all-targets -- -D warnings
  cargo test --offline -p velody-align --test cpu missing_runtime
)
bash "$here/build.sh" "$1" "$ALIGN_PROBE"
"$1" -Bu "$here/reference.py" "$ALIGN_PROBE" "${@:2}"
for dir in missing broken; do
  mkdir -p "$ALIGN_PROBE/$dir/align"
  ln -s ../libvelody_align.so "$ALIGN_PROBE/$dir/libvelody_align.so"
done
for file in demucs mms resample; do printf 'not a model' > "$ALIGN_PROBE/broken/align/$file.pt"; done
cd "$work/crate"
cargo test --offline -p velody-align --test cpu eager_cpu -- --ignored --nocapture
