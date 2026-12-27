"""What the resident helpers (align.py, palate.py, depth.py) share: how they take their requests, and how they run a program meanwhile.

They run in environments of their own, so this needs nothing but Python."""
from __future__ import annotations

import os
import select
import subprocess
import sys
from collections.abc import Iterator


def requests(idle: float) -> Iterator[bytes]:
    """The rows on stdin, one by one, until nobody has asked for `idle` seconds. Several may come in one breath: whoever waits with
    select() for the next one must not have it in a buffer already, so nothing else may read stdin."""
    waiting, source = b"", sys.stdin.fileno()
    while True:
        *rows, waiting = waiting.split(b"\n")
        yield from rows
        # guard: buffered-select: os.read takes what is there, and no reader with a buffer touches it
        if not select.select([source], [], [], idle)[0] or not (more := os.read(source, 1 << 16)):
            return
        waiting += more


def output(command: list[str]) -> bytes:
    """What a program writes. It gets no stdin: ffmpeg reads whatever is there, and that would be the next request."""
    return subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=300).stdout
