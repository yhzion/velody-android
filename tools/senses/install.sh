#!/usr/bin/env bash
# What Velody hears and remembers with, once per machine: an environment, two models (3.5 GB) and the Bible. Safe to run again.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
units="$HOME/.config/systemd/user"
venv="$HOME/.local/share/velody/senses/venv"
uv venv -q --allow-existing --python 3.12 "$venv"
uv pip install -q --python "$venv/bin/python" -r "$here/requirements.txt"
# The unit runs offline, so the very revisions it opens are fetched here.
"$venv/bin/python" - "$here/server.py" <<'PY'
import ast, sys
from huggingface_hub import snapshot_download

named = {}
for line in ast.parse(open(sys.argv[1]).read()).body:
    if isinstance(line, ast.Assign) and isinstance(line.targets[0], ast.Tuple) and line.targets[0].elts[0].id in ("EAR", "MEANING"):
        repo, revision = ast.literal_eval(line.value)
        snapshot_download(repo, revision=revision, allow_patterns=["*.json", "*.jinja", "*.model", "*.txt", "*.safetensors"])
PY
"$venv/bin/python" "$here/bible.py"
mkdir -p "$units"
install -m 0644 "$here"/../systemd/velody-senses.service "$here"/../systemd/velody-growth.{service,timer} "$units/"
systemctl --user daemon-reload
echo "Ready. To start, now and at every boot: systemctl --user enable --now velody-senses velody-growth.timer"
