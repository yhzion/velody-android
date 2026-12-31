"""What her feelings are called, read from the page's own file, so that a prompt never offers what the page does not have."""
from __future__ import annotations

import functools
import re

from common import WEB


def _object(text: str, name: str) -> str:
    return text.split(f"export const {name} = {{", 1)[1].split("\n};", 1)[0]


@functools.cache
def feelings() -> str:
    text = (WEB / "face.js").read_text()
    return " ".join(re.findall(r"^  ([a-z]+): \{ at:", _object(text, "EMOTIONS"), re.M))
