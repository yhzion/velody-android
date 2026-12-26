from __future__ import annotations

import hmac
import os
import re
import secrets
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

FOLDER = Path.home() / ".local/share/velody/podcasts"
TOKEN_FILE = Path(os.environ.get("VELODY_GATEWAY_TOKEN_FILE") or Path.home() / ".config/velody/gateway.token")
PREFIX = "/podcasts/"
LIFETIME_S = 2 * 3600
_ID = re.compile(r"velody-pod-[0-9a-f]{32}")
_PATH = re.compile(rf"{PREFIX}({_ID.pattern})\.m4a")


def episode_file(episode: str) -> Path | None:
    return FOLDER / f"{episode}.m4a" if _ID.fullmatch(episode) else None


def signing_key() -> bytes:
    key = TOKEN_FILE.read_bytes().strip()
    if not key:
        raise ValueError("missing playback signing key")
    return key


def _sign(key: bytes, path: str, expires: str, nonce: str) -> str:
    return hmac.digest(key, f"velody-podcast-v1\n{path}\n{expires}\n{nonce}".encode(), "sha256").hex()


def playback_url(origin: str, episode: str, key: bytes) -> str:
    if episode_file(episode) is None:
        raise ValueError("invalid episode id")
    path = f"{PREFIX}{episode}.m4a"
    expires, nonce = str(int(time.time()) + LIFETIME_S), secrets.token_hex(16)
    return f"{origin}{path}?" + urlencode({"until": expires, "play": nonce, "sig": _sign(key, path, expires, nonce)})


def authorized_file(target: str) -> Path | None:
    """One temporary playback URL also authorizes the player's subsequent range requests."""
    url = urlsplit(target)
    match = _PATH.fullmatch(url.path)
    if not match:
        return None
    try:
        query = parse_qs(url.query, max_num_fields=3)
        expires, nonce, signature = (query.get(name, []) for name in ("until", "play", "sig"))
        if not (len(expires) == len(nonce) == len(signature) == 1):
            return None
        expiry, play, tag = expires[0], nonce[0], signature[0]
        if not re.fullmatch(r"[0-9]{1,12}", expiry) or not re.fullmatch(r"[0-9a-f]{32}", play) or not re.fullmatch(r"[0-9a-f]{64}", tag):
            return None
        if int(expiry) <= time.time() or not hmac.compare_digest(tag, _sign(signing_key(), url.path, expiry, play)):
            return None
    except (OSError, ValueError):
        return None
    return episode_file(match[1])
