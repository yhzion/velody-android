#!/usr/bin/env bash
# Install or refresh Velody's workstation services (systemd --user).
# Haru (haru-122b.service) and the TTS server (tts-serve.service) are managed outside this repo.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
"$here/../tools/native/build.sh"
dest="$HOME/.config/systemd/user"
mkdir -p "$dest"
# The boss's agent works in a box; without bubblewrap it does not work at all.
command -v bwrap >/dev/null || echo "bubblewrap is missing (apt install bubblewrap): the agent will refuse every job" >&2
# The gateway reads repeated entries of the company calendar with this, and does not start without it.
/usr/bin/python3 -c 'import dateutil' 2>/dev/null || echo "python3-dateutil is missing (apt install python3-dateutil): the gateway will not start" >&2
# What the agent reads and writes documents with. The box sees this folder and no other python packages of the user.
libs="$HOME/.local/share/velody/agent-libs"
if [ ! -d "$libs/openpyxl" ]; then
  uv pip install --quiet --python /usr/bin/python3 --target "$libs" openpyxl python-docx python-pptx pypdf reportlab pandas
fi
services=(velody-stt.service velody-bridge.service velody-queue.service velody-gateway.service)
for unit in "${services[@]}"; do
  install -m 0644 "$here/systemd/$unit" "$dest/$unit"
done
# velody-voiceprint.service was the 0.x STT + voiceprint server; velody-stt replaces it.
if [ -f "$dest/velody-voiceprint.service" ]; then
  systemctl --user disable --now velody-voiceprint.service || true
  rm -f "$dest/velody-voiceprint.service"
fi
# The queue starts before the gateway, which normally makes this file on first use.
(umask 077; python3 - <<'PY'
import os
import secrets
from pathlib import Path

token = Path(os.environ.get('VELODY_GATEWAY_TOKEN_FILE') or Path.home() / '.config/velody/gateway.token')
token.parent.mkdir(parents=True, exist_ok=True)
if not (token.exists() and token.read_text(encoding='utf-8').strip()):
    with token.open('a', encoding='utf-8') as out:
        os.fchmod(out.fileno(), 0o600)
        out.write(secrets.token_urlsafe(24))
PY
)
systemctl --user daemon-reload
systemctl --user enable "${services[@]}"
systemctl --user restart "${services[@]}"
systemctl --user --no-pager --lines=0 status "${services[@]}"
