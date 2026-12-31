#!/usr/bin/env bash
# What Velody makes his surroundings in 3D with on a way, once per machine: an environment and one model (140 MB). Safe to run again.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
units="$HOME/.config/systemd/user"
venv="$HOME/.local/share/velody/reality/venv"
export PATH="$HOME/.local/bin:$PATH"
mkdir -p "$venv" "$units"
uv venv -q --allow-existing --python 3.12 "$venv"
uv pip install -q --python "$venv/bin/python" -r "$here/requirements.txt"
# MoGe's own list asks for a web demo and a compiler extension that the model does not use; what it does use is in requirements.txt.
uv pip install -q --python "$venv/bin/python" --no-deps "moge @ git+https://github.com/microsoft/MoGe.git@7ff472ddecc2f05fa2efc5396337b3e0de5f7247"
# The unit runs offline, so the very revision it opens is fetched here.
"$venv/bin/python" - "$here/server.py" <<'PY'
import ast, sys
from huggingface_hub import hf_hub_download

for line in ast.parse(open(sys.argv[1]).read()).body:
    if isinstance(line, ast.Assign) and isinstance(line.targets[0], ast.Tuple) and line.targets[0].elts[0].id == "MODEL":
        repo, revision = ast.literal_eval(line.value)
        hf_hub_download(repo, "model.pt", revision=revision)
PY
install -m 0644 "$here"/../systemd/velody-reality.service "$units/"
systemctl --user daemon-reload
echo "Ready. To start, now and at every boot: systemctl --user enable --now velody-reality"
