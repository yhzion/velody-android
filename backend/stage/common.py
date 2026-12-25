"""Where the stage keeps its things, and what every part of it shares."""
from __future__ import annotations

import os
import re
from pathlib import Path

WEB = Path(__file__).resolve().parent / "web"
DATA = Path(os.environ.get("CUE_DATA", Path.home() / ".local/share/velody/stage"))  # fonts, materials, recordings
MATERIALS = DATA / "materials"
TILES = DATA / "tiles"  # reusable surfaces, not part of a particular performance
RECORDINGS = DATA / "recordings"
SONGS = Path.home() / ".local/share/velody/songs/stage"
TOKEN_FILE = Path.home() / ".config/velody/gateway.token"
PORT = int(os.environ.get("CUE_PORT", "8122"))
STAGE_URL = os.environ.get("CUE_URL", f"http://100.97.34.29:{PORT}")  # the address phones use; YouTube checks it
DEFAULT_MODEL = os.environ.get("CUE_MODEL", "")  # empty: what the boss has chosen
AGENT = {"User-Agent": "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)"}
BROWSER = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36"
for folder in (MATERIALS, TILES, RECORDINGS, SONGS):
    folder.mkdir(parents=True, exist_ok=True)
IN_3D = re.compile(r"(?:3\s?d|[3삼]\s?차원|삼디|쓰리\s?디|입체)\s?(?:모델|모형|(?:적)?으?로(?![딩고봇]))", re.IGNORECASE)  # he wants to see the thing itself in 3D
