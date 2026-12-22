"""Things out of photographs: a photo goes to the resident 3D maker, its cut-out poster and its GLB come back."""
from __future__ import annotations

import hashlib
import http.client
import logging
import struct
import threading
import time
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path

from common import MATERIALS

log = logging.getLogger("solids")
MAKER = ("127.0.0.1", 8189)
RECIPE = "2"  # part of every key: a better maker makes everything anew
makers = ThreadPoolExecutor(3)
making: dict[str, Future] = {}  # file name -> the work that produces it, while it is under way
lock = threading.Lock()


def order(photo_key: str) -> str:
    """Starts making the thing in this photo, unless it exists, and returns its key at once."""
    photo = (MATERIALS / photo_key).read_bytes()
    stem = "3d-" + hashlib.sha1(RECIPE.encode() + photo).hexdigest()[:12]
    names = f"{stem}.png", f"{stem}.glb"
    with lock:
        if names[1] not in making and not all((MATERIALS / n).is_file() for n in names):
            for n in names:
                making[n] = Future()
            makers.submit(make, photo, *(making[n] for n in names), *names)
    return names[1]


def job(path: Path) -> Future | None:
    """The work that will produce this file (a thing or its poster), if it is under way."""
    return making.get(path.name)


def make(photo: bytes, poster: Future, thing: Future, *names: str) -> None:
    t0 = time.monotonic()
    try:
        link = http.client.HTTPConnection(*MAKER, timeout=90)
        try:
            link.request("POST", "/solid", photo)
            answer = link.getresponse()
            if answer.status != 200:
                raise RuntimeError(f"3D maker: {answer.status} {answer.read().decode()[:200]}")
            for name, future in zip(names, (poster, thing)):
                size = answer.read(4)
                data = answer.read(struct.unpack("<I", size)[0]) if len(size) == 4 else b""
                if not data:
                    raise RuntimeError("3D maker: nothing took shape")
                part = MATERIALS / f"{name}.part"
                part.write_bytes(data)
                part.rename(MATERIALS / name)
                future.set_result(None)
                log.info("%s after %.1fs, %.1f MB", name, time.monotonic() - t0, len(data) / 1e6)
        finally:
            link.close()
    except Exception as exc:  # noqa: BLE001
        log.warning("%s failed: %s", names[1], str(exc)[:200])
        for future in (poster, thing):
            if not future.done():
                future.set_exception(exc)
    finally:
        with lock:
            for name in names:
                making.pop(name, None)
