"""Where the stage keeps its things, and what every part of it shares."""

from __future__ import annotations

import os
from pathlib import Path

from asset_mount import directory
from contextlib import contextmanager


WEB = Path(__file__).resolve().parent / "web"
DATA = Path(os.environ.get("CUE_DATA", Path.home() / ".local/share/velody/stage"))  # fonts, materials, recordings
MATERIALS = DATA / "materials"
LOCAL_TILES = DATA / "tiles"
NAS_TEXTURES = "CUE_TEXTURES" in os.environ
TILES = Path(os.environ["CUE_TEXTURES"]) if NAS_TEXTURES else LOCAL_TILES
NAS_MOUNT = Path(os.environ.get("CUE_ASSET_MOUNT", "/mnt/nas-home"))
NAS_SOURCE = os.environ.get("CUE_ASSET_SOURCE", "")
RECORDINGS = DATA / "recordings"
SONGS = Path.home() / ".local/share/velody/songs/stage"
TOKEN_FILE = Path.home() / ".config/velody/gateway.token"
PORT = int(os.environ.get("CUE_PORT", "8122"))
STAGE_URL = os.environ.get("CUE_URL", f"http://100.97.34.29:{PORT}")  # the address phones use; YouTube checks it
DEFAULT_MODEL = os.environ.get("CUE_MODEL", "")  # empty: what the boss has chosen
AGENT = {"User-Agent": "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)"}
BROWSER = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36"
for folder in (MATERIALS, LOCAL_TILES, RECORDINGS, SONGS):
    folder.mkdir(parents=True, exist_ok=True)


@contextmanager
def texture_directory(path=None):
    path = TILES if path is None else path
    if NAS_TEXTURES and path == TILES:
        with directory(path, NAS_MOUNT, NAS_SOURCE) as fd:
            yield fd
    else:
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
        try:
            yield fd
        finally:
            os.close(fd)
