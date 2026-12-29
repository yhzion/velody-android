"""The binary frames of the cast line, as README.md says them byte by byte. The conversations (play/) and the watch of the
tests read this file; `frames/` holds examples of it."""

import re

NAMES = {1: "video_config", 2: "key", 3: "delta", 4: "audio_config", 5: "audio"}  # byte 0
HEAD = 9  # the kind, then the time in eight bytes
LIMIT = 2**22  # bytes of one message that the stage takes
GEOMETRY = re.compile(rb"VD1:([0-3]),([01]),([0-9]{1,5}),([0-9]{1,5}),([0-9]{1,4});")
START = (b"\x00\x00\x01", b"\x00\x00\x00\x01")  # a start code of Annex B


def head(data: bytes) -> str:
    """What is wrong with the head and the size, or "": all that the stage looks at, and more (it passes any time on)."""
    if len(data) < HEAD:
        return "shorter than its head"
    if len(data) > LIMIT:
        return "longer than a message may be"
    if data[0] not in NAMES:
        return f"no kind {data[0]}"
    if data[1] & 0x80:
        return "a time below zero"
    return ""


def units(stream: bytes) -> set[int]:
    """The types of the NAL units of an H.264 stream in Annex B."""
    return {unit[0] & 0x1F for unit in stream.split(b"\x00\x00\x01")[1:] if unit}


def whole(data: bytes) -> str:
    """What is wrong with a frame as a sender builds it, its head and its content, or ""."""
    if why := head(data):
        return why
    kind, body = data[0], data[HEAD:]
    if kind == 1:
        if len(body) < 4 or not int.from_bytes(body[:2]) or not int.from_bytes(body[2:4]):
            return "no width and height"
        rest = body[4:]
        if rest.startswith(b"VD1:"):
            said = GEOMETRY.match(rest)
            if not said or int(said[3]) > 10000 or int(said[4]) > 10000 or int(said[5]) > 1250:
                return "a geometry out of range"
            rest = rest[said.end() :]
        if not rest.startswith(START) or not {7, 8} <= units(rest):
            return "no SPS and PPS behind start codes"
    elif kind in (2, 3):
        if not body.startswith(START):
            return "no start code"
        if (5 in units(body)) != (kind == 2):
            return "a whole picture has an IDR slice, a part has none"
    elif not body:
        return "no content"
    return ""
