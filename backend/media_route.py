"""Music media serving for the bridge: range-enabled HTTP for cached tracks."""

from __future__ import annotations

import json
import mimetypes
import re
from pathlib import Path

MUSIC_DIR = Path.home() / ".local/share/velody/music"
ID_RE = re.compile(r"^[A-Za-z0-9_-]{6,20}$")


def resolve(track_ref: str) -> Path | None:
    """Cached file for ``<id>`` or ``<id>.<ext>``; never leaves MUSIC_DIR."""
    track_id = (track_ref or "").split(".", 1)[0]
    if track_id.startswith("velody-pod-") or not ID_RE.match(track_id):
        return None
    for candidate in MUSIC_DIR.glob(f"{track_id}.*"):
        if candidate.is_file():
            return candidate
    return None


def handle(handler, path: str) -> bool:
    """Serve /media/<track_id>. Returns False when the path is not media."""
    if not path.startswith("/media/"):
        return False
    track_id = path[len("/media/"):].split("?", 1)[0]
    target = resolve(track_id)
    if target is None:
        handler.send_response(404)
        handler.send_header("Content-Type", "application/json")
        handler.end_headers()
        handler.wfile.write(json.dumps({"ok": False, "error": "not found"}).encode())
        return True
    data = target.read_bytes()
    ctype = mimetypes.guess_type(target.name)[0] or "audio/mp4"
    size = len(data)
    start, end = 0, size - 1
    range_header = handler.headers.get("Range")
    if range_header and range_header.startswith("bytes="):
        match = re.match(r"bytes=(\d*)-(\d*)", range_header)
        if match and (match.group(1) or match.group(2)):
            start = int(match.group(1)) if match.group(1) else max(0, size - int(match.group(2)))
            end = int(match.group(2)) if match.group(1) and match.group(2) else size - 1
            end = min(end, size - 1)
    handler.send_response(206 if range_header else 200)
    handler.send_header("Content-Type", ctype)
    handler.send_header("Accept-Ranges", "bytes")
    handler.send_header("Content-Length", str(end - start + 1))
    if range_header:
        handler.send_header("Content-Range", f"bytes {start}-{end}/{size}")
    handler.send_header("Connection", "close")
    handler.end_headers()
    handler.wfile.write(data[start:end + 1])
    return True
