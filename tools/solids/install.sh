#!/usr/bin/env bash
# What turns the picture of a thing into the thing in 3D, once per machine: Pixal3D and its parts (10 GB) for a second ComfyUI of its own. Safe to run again.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
units="$HOME/.config/systemd/user"
export PATH="$HOME/.local/bin:$PATH"
[ -x "$HOME/llms/comfyui/.venv/bin/python" ] || { echo "ComfyUI 0.49 or later is missing in ~/llms/comfyui" >&2; exit 1; }
PYTHONPATH="$here/../../backend" /usr/bin/python3 "$here/../../backend/stage/solids.py"
mkdir -p "$units" "$HOME"/.local/share/velody/solids/{in,out,user}
install -m 0644 "$here/../systemd/velody-solids.service" "$units/"
systemctl --user daemon-reload
echo "Ready. To start, now and at every boot: systemctl --user enable --now velody-solids"
