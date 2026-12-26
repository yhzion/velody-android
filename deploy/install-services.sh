#!/usr/bin/env bash
# Install or refresh Velody's workstation services (systemd --user).
# Haru (haru-122b.service) and the TTS server (tts-serve.service) are managed outside this repo.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
dest="$HOME/.config/systemd/user"
mkdir -p "$dest"
# The boss's agent works in a box; without bubblewrap it does not work at all.
command -v bwrap >/dev/null || echo "bubblewrap is missing (apt install bubblewrap): the agent will refuse every job" >&2
# The gateway reads repeated entries of the company calendar with this, and does not start without it.
/usr/bin/python3 -c 'import dateutil' 2>/dev/null || echo "python3-dateutil is missing (apt install python3-dateutil): the gateway will not start" >&2
# yt-dlp opens Chrome's cookies with this; without it a song cannot be asked for as the one signed in to YouTube there.
/usr/bin/python3 -c 'import secretstorage' 2>/dev/null || echo "python3-secretstorage is missing (apt install python3-secretstorage): Chrome's YouTube cookies cannot be read" >&2
# What the agent reads and writes documents with. The box sees this folder and no other python packages of the user.
libs="$HOME/.local/share/velody/agent-libs"
if [ ! -d "$libs/openpyxl" ]; then
  uv pip install --quiet --python /usr/bin/python3 --target "$libs" openpyxl python-docx python-pptx pypdf reportlab pandas
fi
for unit in velody-stt velody-bridge velody-gateway; do
  install -m 0644 "$here/systemd/$unit.service" "$dest/$unit.service"
done
# velody-voiceprint.service was the 0.x STT + voiceprint server; velody-stt replaces it.
if [ -f "$dest/velody-voiceprint.service" ]; then
  systemctl --user disable --now velody-voiceprint.service || true
  rm -f "$dest/velody-voiceprint.service"
fi
# velody-solids.service turned photographs into 3D things; that is gone, and public 3D models need no service.
if [ -f "$dest/velody-solids.service" ]; then
  systemctl --user disable --now velody-solids.service || true
  rm -f "$dest/velody-solids.service"
fi
systemctl --user daemon-reload
systemctl --user enable velody-stt.service velody-bridge.service velody-gateway.service
systemctl --user restart velody-stt.service velody-bridge.service velody-gateway.service
systemctl --user --no-pager --lines=0 status velody-stt.service velody-bridge.service velody-gateway.service
