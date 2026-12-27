"""The streets of the map that follows him (``web/nav.js``): OpenFreeMap's vector tiles of OpenStreetMap, fetched by the stage, so that
the page loads nothing foreign."""
from __future__ import annotations

import gzip
import re
from urllib.parse import unquote

from finder import fetch

SOURCE = "https://tiles.openfreemap.org/"
PATHS = re.compile(r"planet(?:/[\w-]+/\d{1,2}/\d{1,7}/\d{1,7}\.pbf)?|styles/\w+|fonts/[\w ,-]+/\d{1,5}-\d{1,5}\.pbf|sprites/(?:[\w-]+/)*[\w@-]+\.(?:json|png)"
                   r"|natural_earth/(?:\w+/)*\d+\.png")
TYPES = {"pbf": "application/x-protobuf", "png": "image/png"}  # the others are JSON
LASTING = "private, max-age=604800"  # a tile's address names its edition
FRESH = "private, max-age=3600"  # what names the edition that is current


def get(path: str, squeeze: bool) -> tuple[bytes, list[tuple[str, str]]]:
    """(body, headers) of what stands at ``path`` there. LookupError for a path that is none of the map's."""
    path = unquote(path)
    if not PATHS.fullmatch(path):
        raise LookupError(path)
    body = fetch(SOURCE + path, 8)
    kind = TYPES.get(path.rpartition(".")[2], "application/json")
    headers = [("Content-Type", kind), ("Cache-Control", FRESH if path == "planet" or path.startswith("styles/") else LASTING)]
    if squeeze and kind != "image/png":
        body = gzip.compress(body, 5)
        headers += [("Content-Encoding", "gzip"), ("Vary", "Accept-Encoding")]
    return body, [*headers, ("Content-Length", str(len(body)))]
