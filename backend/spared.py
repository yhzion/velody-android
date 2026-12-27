"""What she can do without. She goes on when it fails, but never in silence: on 2026-12-23 a misspelt name in the painter's code was taken for his absence, and no
picture was painted until somebody wondered."""

from __future__ import annotations

import logging
from collections.abc import Iterator
from contextlib import contextmanager

log = logging.getLogger("velody.spared")


@contextmanager
def spared(what: str, often: bool = False) -> Iterator[None]:
    """Goes on without ``what`` when it fails, and says so in the log, where the night's look at her own mistakes finds it (``growth.errors``).
    ``often``: that it fails is nothing unusual, like a picture somewhere in the web: one line, without where it happened."""
    try:
        yield
    except Exception as exc:  # noqa: BLE001  it is what this is for
        if often:
            log.info("went on without %s: %s", what, type(exc).__name__)
        else:
            log.warning("went on without %s", what, exc_info=True)
