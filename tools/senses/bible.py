"""Puts the Korean Bible where ``backend/scripture.py`` looks for it: ``python bible.py`` in the environment of the senses service (it needs pyarrow).

The text is the 개역한글판 of 1961, as the data set ``k-mktr/korean_bible_ko`` on Hugging Face has it. The revision is pinned and the count of the verses checked."""

import io
import json
import os
import urllib.request
from collections import defaultdict
from pathlib import Path

import pyarrow.parquet as pq

REVISION = os.environ.get("BIBLE_REVISION", "13dce8f062135ee2bb67f785d6d22e6107bbb57f")
URL = f"https://huggingface.co/datasets/k-mktr/korean_bible_ko/resolve/{REVISION}/data/data.parquet"
TO = Path(os.environ.get("VELODY_BIBLE", Path.home() / ".local/share/velody/bible-krv.json"))

rows = pq.read_table(io.BytesIO(urllib.request.urlopen(URL, timeout=120).read()), columns=["book_number", "chapter", "verse_number", "text"]).to_pylist()
chapters: dict[str, dict[int, str]] = defaultdict(dict)
for row in rows:
    chapters[f"{row['book_number']}:{row['chapter']}"][row["verse_number"]] = " ".join((row["text"] or "").split())
if len(chapters) != 1189:
    raise SystemExit(f"{len(chapters)} chapters instead of 1189: nothing was written")
TO.parent.mkdir(parents=True, exist_ok=True)
# A verse that the translation leaves out keeps its number.
TO.write_text(json.dumps({key: [verses.get(n, "(없음)") for n in range(1, max(verses) + 1)] for key, verses in chapters.items()}, ensure_ascii=False), encoding="utf-8")
print(f"{len(rows)} verses in {len(chapters)} chapters: {TO}")
