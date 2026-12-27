#!/usr/bin/env bash
# What Velody sees the road with on a way, once per machine: an environment and three models (230 MB). Safe to run again.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
units="$HOME/.config/systemd/user"
home="$HOME/.local/share/velody/eyes"
venv="$home/venv"
export PATH="$HOME/.local/bin:$PATH"
mkdir -p "$home" "$units"
uv venv -q --allow-existing --python 3.12 "$venv"
uv pip install -q --python "$venv/bin/python" -r "$here/requirements.txt"
# The unit runs offline, so the very revisions it opens are fetched here.
"$venv/bin/python" - "$here/server.py" <<'PY'
import ast, sys
from huggingface_hub import snapshot_download

for line in ast.parse(open(sys.argv[1]).read()).body:
    if isinstance(line, ast.Assign) and isinstance(line.targets[0], ast.Tuple) and line.targets[0].elts[0].id in ("THINGS", "DEPTH"):
        repo, revision = ast.literal_eval(line.value)
        snapshot_download(repo, revision=revision, allow_patterns=["*.json", "*.safetensors"])
PY
lanes="$home/yolop-640-640.onnx"
sum=cd66a3e0087a7258ae07768cc02cb742eed93865727ae4c9baf969b8fa190696
if ! echo "$sum  $lanes" | sha256sum -c --status 2>/dev/null; then
    curl -sSfL -o "$lanes" https://raw.githubusercontent.com/hustvl/YOLOP/8d8f68df318c71f01d6f813c024df646c7d1978f/weights/yolop-640-640.onnx
    echo "$sum  $lanes" | sha256sum -c --quiet
fi
install -m 0644 "$here"/../systemd/velody-eyes.service "$units/"
systemctl --user daemon-reload
echo "Ready. To start, now and at every boot: systemctl --user enable --now velody-eyes"
