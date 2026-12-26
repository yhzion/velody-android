"""What was said some time ago, found by what it means. ``memory.py`` keeps the facts about him, of which the mind is given
the surest; here they are all found, and everything else: what he and Velody have said to each other, what was said around him (``support_store.py``) and the minutes of it.

The words themselves are kept, not somebody's account of them, and a question finds the ones that mean the same (``senses.mean``). The index is made from the two stores and holds
nothing of its own: what is forgotten there is gone here with the next question. Without the senses the letters are compared, which finds half as much."""

from __future__ import annotations

import hashlib
import logging
import math
import os
import re
import sqlite3
import threading
import time
from collections import Counter
from contextlib import closing
from pathlib import Path

import numpy as np

import senses

log = logging.getLogger("velody.recall")

PATH = Path(os.environ.get("VELODY_RECALL_DB", Path.home() / ".local/share/velody/recall.db"))
ANSWERED_S = 180  # an answer so long after his words belongs to something else
PIECE = 420  # characters of what was said around him that are one piece
FACTS = 3  # so many facts about him come along in any case
AT_ONCE = 256  # so many new pieces are read in one go
KINDS = {"fact": "보스에 대해 아는 것", "talk": "보스와 벨로디가 나눈 말", "heard": "보스 곁에서 오간 말", "notes": "그때의 요약"}


def talks(turns: list[tuple[int, float, str, str]]) -> dict[str, tuple[float, str]]:
    """His words with the answer to them, from (id, when, who, text)."""
    pieces: dict[str, tuple[float, str]] = {}
    key, began = "", 0.0
    for id, at, who, text in turns:
        if who == "user":
            key, began = f"talk/{id}", at
            pieces[key] = (at, f"보스: {text}")
        elif who == "assistant" and key and at - began < ANSWERED_S and len(pieces[key][1]) < 900:
            pieces[key] = (began, f"{pieces[key][1]}\n벨로디: {text}"[:1200])
    return pieces


def heard(lines: list[tuple[int, str, float, str]]) -> dict[str, tuple[float, str]]:
    """What was said around him in pieces of some sentences, from (id, record, when, text). A piece that is full does not change any more."""
    pieces: dict[str, tuple[float, str]] = {}
    key, of = "", ""
    for id, record, at, text in lines:
        if not key or record != of or len(pieces[key][1]) + len(text) > PIECE:
            key, of = f"heard/{id}", record
            pieces[key] = (at, text)
        else:
            pieces[key] = (pieces[key][0], f"{pieces[key][1]}\n{text}")
    return pieces


def _pairs(text: str) -> Counter:
    return Counter(pair for word in re.findall(r"[0-9a-z]+|[가-힣]+", text.lower()) for pair in ([word[i:i + 2] for i in range(len(word) - 1)] or [word]))


def by_letters(question: str, texts: list[str]) -> np.ndarray:
    """How well each text fits by its pairs of letters (BM25)."""
    docs = [_pairs(text) for text in texts]
    sizes = [sum(doc.values()) for doc in docs]
    usual, seen = max(1.0, sum(sizes) / max(1, len(sizes))), Counter(pair for doc in docs for pair in doc)
    weight = {pair: math.log(1 + (len(docs) - seen[pair] + 0.5) / (seen[pair] + 0.5)) for pair in _pairs(question) if pair in seen}
    return np.array([sum(w * doc[pair] * 2.2 / (doc[pair] + 0.3 + 0.9 * size / usual) for pair, w in weight.items() if pair in doc) for doc, size in zip(docs, sizes)], np.float32)


class Recall:
    def __init__(self, memory_db: str | os.PathLike, support_db: str | os.PathLike, path: str | os.PathLike | None = None, mean=senses.mean):
        self.memory_db, self.support_db, self.path, self.mean = Path(memory_db), Path(support_db), Path(path or PATH), mean
        self._lock = threading.Lock()
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.path.touch(mode=0o600)
        with closing(sqlite3.connect(self.path)) as db, db:
            db.execute("CREATE TABLE IF NOT EXISTS vectors (key TEXT PRIMARY KEY, of TEXT NOT NULL, vector BLOB NOT NULL)")

    def _rows(self, db: Path, query: str) -> list[tuple]:
        if not db.is_file():
            return []
        with closing(sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=5)) as source:
            try:
                return source.execute(query).fetchall()
            except sqlite3.OperationalError as exc:  # it is there but was never written to
                log.warning("nothing to read in %s: %s", db.name, exc)
                return []

    def pieces(self) -> dict[str, tuple[float, str]]:
        """All there is to find: key -> (when, words)."""
        found = talks(self._rows(self.memory_db, "SELECT id, ts, role, text FROM turns WHERE role IN ('user', 'assistant') ORDER BY id"))
        for key, value, evidence, at in self._rows(self.memory_db, "SELECT key, value, evidence, updated_ts FROM facts"):
            found[f"fact/{key}"] = (at, f"{key}: {value}" + (f" ({evidence})" if evidence else ""))
        found |= heard(self._rows(self.support_db, "SELECT id, record, at, text FROM lines WHERE kind <> 'song' ORDER BY record, id"))
        for record, began, title, summary in self._rows(self.support_db, "SELECT id, began, title, summary FROM records WHERE summary <> ''"):
            found[f"notes/{record}"] = (began, f"{title}\n{_plain(summary)}"[:1600])
        return found

    def _vectors(self, pieces: dict[str, tuple[float, str]]) -> np.ndarray:
        """One row for each piece. Only what is new or has changed is read."""
        marks = {key: hashlib.sha1(text.encode()).hexdigest()[:16] for key, (_, text) in pieces.items()}
        with closing(sqlite3.connect(self.path, timeout=10)) as db, db:
            known = {key: (of, vector) for key, of, vector in db.execute("SELECT key, of, vector FROM vectors")}
            db.executemany("DELETE FROM vectors WHERE key = ?", [(key,) for key in known if key not in pieces])
            new = [key for key in pieces if known.get(key, ("",))[0] != marks[key]]
            for at in range(0, len(new), AT_ONCE):
                some = new[at:at + AT_ONCE]
                rows = [(key, marks[key], row.astype(np.float32).tobytes()) for key, row in zip(some, self.mean([pieces[key][1] for key in some]), strict=True)]
                db.executemany("INSERT OR REPLACE INTO vectors VALUES (?,?,?)", rows)
                known |= {key: (of, vector) for key, of, vector in rows}
        return np.stack([np.frombuffer(known[key][1], np.float32) for key in pieces])

    def find(self, question: str, most: int = 8, before: float | None = None) -> list[dict]:
        """What was said that may answer ``question``, the best first, and then the facts about him that come closest: {"when", "what", "words"}. ``before``: nothing newer than that, which stands in the present talk anyway."""
        with self._lock:
            pieces = {key: piece for key, piece in self.pieces().items() if len(piece[1]) > 5}
            if not pieces or not question.strip():
                return []
            began = time.monotonic()
            try:
                scores = self._vectors(pieces) @ self.mean([question], True, 3.0)[0]
            except (OSError, ValueError, KeyError) as exc:
                log.warning("the letters must do: %s", exc)
                scores = by_letters(question, [text for _, text in pieces.values()])
                scores[scores <= 0] = -np.inf
            keys = list(pieces)
            ranked = [int(n) for n in np.argsort(-scores) if np.isfinite(scores[n]) and (before is None or pieces[keys[n]][0] < before)]
            order = ranked[:most] + [n for n in ranked if keys[n].startswith("fact/")][:FACTS]  # they are short, and much talk about the same would hide them
            order = list(dict.fromkeys(order))
            log.info("recall among %d pieces in %.2f s", len(pieces), time.monotonic() - began)
        return [{"when": time.strftime("%Y-%m-%d %H:%M", time.localtime(pieces[keys[n]][0])), "what": KINDS[keys[n].split("/")[0]], "words": pieces[keys[n]][1]} for n in order]


def _plain(summary: str) -> str:
    """The words of the minutes without their form."""
    return " ".join(re.sub(r'"(?:title|overview|points|details|topic|text|next)":|[\[\]{}"]', " ", summary).split())
