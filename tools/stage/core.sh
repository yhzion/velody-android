#!/usr/bin/env bash
# Builds what the song screen works out in Rust and puts it beside the page. The result is part of the repository, so that a
# phone or a server never needs a compiler; build it again after a change in backend/stage/core.
set -euo pipefail
here="$(cd "$(dirname "$0")/../../backend/stage" && pwd)"
cd "$here/core"
cargo build --release --target wasm32-unknown-unknown
install -m 0644 "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/velody_core.wasm" "$here/web/core.wasm"
ls -l "$here/web/core.wasm"
