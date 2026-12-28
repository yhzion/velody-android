"""A document he has been given, made fit to be shown on his screen: the pages of a PDF as pictures, a picture or a page of HTML as it is (the server
gives those out shut in, ``director.SHUT_IN``), and of the rest the words and the tables. What is made to be fetched lies in ``SHOWN``, by what the
file was when it was read."""

from __future__ import annotations

import asyncio
import csv
import hashlib
import os
import io
import logging
import re
import shutil
import subprocess
import tempfile
import time
import zipfile
from collections.abc import Iterator
from pathlib import Path
from xml.etree import ElementTree

from common import DATA

log = logging.getLogger("paper")

SHOWN = DATA / "papers"
PAGES = 20  # of a PDF so many are drawn
WIDTH = 1240  # pixels of a page: sharp on the unfolded screen
LARGEST = 30_000_000  # bytes of a file, and of one part of a packed one
CHARS = 200_000  # of words so many are sent
GONE = "This file is no longer there. It may have been moved or deleted."
UNSHOWN = "This file can't be opened here. It is still on your computer."
PICTURES = {".png", ".jpg", ".jpeg", ".webp", ".gif"}


def prune() -> None:
    cutoff = time.time() - 86400
    for folder in SHOWN.glob("*"):
        if re.fullmatch(r"[0-9a-f]{32}|\.making-.*", folder.name) and folder.is_dir() and folder.stat().st_mtime < cutoff:
            shutil.rmtree(folder, ignore_errors=True)


async def cleanup() -> None:
    while True:
        try:
            await asyncio.to_thread(prune)
        except OSError as exc:
            log.warning("preview cleanup: %s", type(exc).__name__)
        await asyncio.sleep(3600)


def shown(path: Path) -> dict:
    """``name`` and what there is to see of the file: ``pages``, ``image``, ``html``, ``blocks`` or, when there is nothing, ``note``."""
    said = {"name": path.name}
    try:
        if path.resolve(strict=True) != path or not path.is_file():  # a link could lead anywhere
            return {**said, "note": GONE}
        stat = path.stat()
    except OSError:
        return {**said, "note": GONE}
    kind = path.suffix.lower()
    try:
        if stat.st_size > LARGEST:
            raise ValueError("too large")
        if kind == ".pdf" or kind in PICTURES or kind in (".html", ".htm"):
            return {**said, **_drawn(path, kind, f"{path}\0{stat.st_mtime_ns}\0{stat.st_size}")}
        if reader := READERS.get(kind):
            return {**said, **_cut(reader(path))}
    except (OSError, ValueError, KeyError, csv.Error, zipfile.BadZipFile, ElementTree.ParseError, subprocess.SubprocessError) as exc:
        log.info("%s is not shown: %s", path.name, repr(exc)[:200])
    return {**said, "note": UNSHOWN}


def _drawn(path: Path, kind: str, what: str) -> dict:
    """What the page fetches for itself."""
    folder = SHOWN / hashlib.sha256(what.encode()).hexdigest()[:32]
    if not folder.is_dir():
        SHOWN.mkdir(parents=True, exist_ok=True)
        making = Path(tempfile.mkdtemp(dir=SHOWN, prefix=".making-"))
        try:
            if kind == ".pdf":
                subprocess.run(["pdftoppm", "-jpeg", "-scale-to-x", str(WIDTH), "-scale-to-y", "-1", "-l", str(PAGES + 1), str(path), str(making / "p")], stdin=subprocess.DEVNULL,
                               check=True, capture_output=True, timeout=60)
            else:
                shutil.copyfile(path, making / f"doc{kind}")
            try:
                making.rename(folder)
            except OSError:
                if not folder.is_dir():  # else another has made it meanwhile
                    raise
        finally:
            shutil.rmtree(making, ignore_errors=True)
    os.utime(folder, None)
    urls = [f"media/papers/{folder.name}/{file.name}" for file in sorted(folder.iterdir())]
    if not urls:
        raise ValueError("no page")
    if kind == ".pdf":
        return {"pages": urls[:PAGES], "more": len(urls) > PAGES}
    return {"image" if kind in PICTURES else "html": urls[0]}


def _cut(blocks: Iterator[dict]) -> dict:
    out, room = [], CHARS
    for block in blocks:
        room -= len(str(block))
        if room < 0:
            return {"blocks": out, "more": True}
        out.append(block)
    if not out:
        raise ValueError("nothing in it")
    return {"blocks": out}


def _text(path: Path) -> str:
    return path.read_text(encoding="utf-8-sig", errors="replace")


def _plain(path: Path) -> Iterator[dict]:
    """In pieces, so that a long one is cut and not lost."""
    for piece in re.split(r"\n\s*\n", _text(path)):
        if piece.strip():
            yield {"p": piece.rstrip()}


def _markdown(path: Path) -> Iterator[dict]:
    words, rows = [], []
    for line in [*_text(path).splitlines(), ""]:
        bare = re.sub(r"\*\*|`", "", line).strip()
        row = bare.startswith("|")
        head = re.match(r"#{1,6}\s+(.*)", bare)
        item = re.match(r"(?:[-*+]|\d{1,3}[.)])\s+(.*)", bare)
        if words and (row or head or item or not bare):
            yield {"p": " ".join(words)}
            words = []
        if row:
            cells = [cell.strip() for cell in bare.strip("|").split("|")]
            if not all(set(cell) <= set("-: ") for cell in cells):  # the line under the names of the columns
                rows.append(cells)
            continue
        if rows:
            yield {"table": rows}
            rows = []
        if head:
            yield {"h": head[1]}
        elif item:
            yield {"li": item[1]}
        elif bare and not bare.startswith("```"):
            words.append(bare)


def _separated(path: Path) -> Iterator[dict]:
    if rows := list(csv.reader(io.StringIO(_text(path)), delimiter="\t" if path.suffix.lower() == ".tsv" else ",")):
        yield {"table": rows}


def _part(packed: zipfile.ZipFile, name: str) -> ElementTree.Element:
    if packed.getinfo(name).file_size > LARGEST:
        raise ValueError("too large")
    return ElementTree.fromstring(packed.read(name))


def _numbered(packed: zipfile.ZipFile, pattern: str) -> list[str]:
    found = (re.fullmatch(pattern, name) for name in packed.namelist())
    return [match[0] for match in sorted(filter(None, found), key=lambda match: int(match[1]))]


W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
S = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
A = "{http://schemas.openxmlformats.org/drawingml/2006/main}"


def _said(element: ElementTree.Element) -> str:
    return "".join(part.text or "" if part.tag == f"{W}t" else "\t" if part.tag == f"{W}tab" else "\n" if part.tag == f"{W}br" else "" for part in element.iter()).strip()


def _paragraphs(body: ElementTree.Element) -> Iterator[dict]:
    for child in body:
        if child.tag == f"{W}tbl":
            yield {"table": [[_said(cell) for cell in row.findall(f"{W}tc")] for row in child.findall(f"{W}tr")]}
        elif child.tag in (f"{W}sdt", f"{W}sdtContent"):
            yield from _paragraphs(child)
        elif child.tag == f"{W}p" and (text := _said(child)):
            style = child.find(f"{W}pPr/{W}pStyle")
            kind = "" if style is None else style.get(f"{W}val", "")
            listed = child.find(f"{W}pPr/{W}numPr") is not None or kind.startswith("List")
            yield {"h" if kind.startswith(("Heading", "Title")) else "li" if listed else "p": text}


def _word(path: Path) -> Iterator[dict]:
    with zipfile.ZipFile(path) as packed:
        if (body := _part(packed, "word/document.xml").find(f"{W}body")) is not None:
            yield from _paragraphs(body)


def _sheets(path: Path) -> Iterator[dict]:
    with zipfile.ZipFile(path) as packed:
        shared = ["".join(t.text or "" for t in item.iter(f"{S}t")) for item in _part(packed, "xl/sharedStrings.xml")] if "xl/sharedStrings.xml" in packed.namelist() else []
        sheets = _numbered(packed, r"xl/worksheets/sheet(\d+)\.xml")
        for number, sheet in enumerate(sheets, 1):
            rows = []
            for row in _part(packed, sheet).iter(f"{S}row"):
                cells: list[str] = []
                for cell in row.findall(f"{S}c"):
                    column = 0
                    for letter in re.match(r"[A-Z]*", cell.get("r", ""))[0]:
                        column = column * 26 + ord(letter) - ord("A") + 1
                    cells += [""] * (min(column, 200) - 1 - len(cells))  # the empty ones before it are not written down
                    value = cell.findtext(f"{S}v") or "".join(t.text or "" for t in cell.iter(f"{S}t"))
                    cells.append(shared[int(value)] if cell.get("t") == "s" and value else value)
                rows.append(cells)
            if rows:
                if len(sheets) > 1:
                    yield {"h": f"Sheet {number}"}
                yield {"table": rows}


def _slides(path: Path) -> Iterator[dict]:
    with zipfile.ZipFile(path) as packed:
        for number, slide in enumerate(_numbered(packed, r"ppt/slides/slide(\d+)\.xml"), 1):
            yield {"h": f"Slide {number}"}
            for line in _part(packed, slide).iter(f"{A}p"):
                if text := "".join(t.text or "" for t in line.iter(f"{A}t")).strip():
                    yield {"p": text}


READERS = {".md": _markdown, ".txt": _plain, ".srt": _plain, ".ics": _plain, ".csv": _separated, ".tsv": _separated,
           ".docx": _word, ".xlsx": _sheets, ".pptx": _slides}
