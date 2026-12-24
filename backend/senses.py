"""The line to Velody's senses (``tools/senses/server.py``): what a place sounds like, and what a text means. It may be away: whoever asks must go on without an answer."""

from __future__ import annotations

import base64
import json
import os
import urllib.request

import numpy as np

URL = os.environ.get("VELODY_SENSES", "http://127.0.0.1:8131")
DIM = 768


def _post(path: str, body: bytes, within: float) -> dict:
    with urllib.request.urlopen(urllib.request.Request(URL + path, data=body), timeout=within) as answer:
        return json.loads(answer.read())


def sound(audio: np.ndarray, within: float = 4.0) -> dict[str, float]:
    """The share of ``audio`` (24 kHz, -1..1) in which each kind of sound can be heard: "speech", "singing", "music", "hymn", "sermon", "meeting", "chat", "crowd", "car"."""
    return _post("/sound", (np.clip(audio, -1, 1) * 32767).astype(np.int16).tobytes(), within)


def mean(texts: list[str], question: bool = False, within: float = 30.0) -> np.ndarray:
    """One row for each text; the more two rows point the same way, the closer their meaning. A question is read otherwise than what may answer it."""
    found = _post("/mean", json.dumps({"texts": texts, "question": question}).encode(), within)
    return np.frombuffer(base64.b64decode(found["vectors"]), np.float32).reshape(-1, DIM)
