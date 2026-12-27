"""What was said around him while conversation support was on (``support.py``): one record for every meeting, with its words, its cards and its summary.

The gateway writes, the stage server reads and forgets for the page; both open the same file. Sound is never kept, only what was understood of it."""

from __future__ import annotations

import json
import os
import sqlite3
import time
import uuid
from contextlib import contextmanager
from pathlib import Path
from typing import Iterator

PATH = Path(os.environ.get("VELODY_SUPPORT_DB", Path.home() / ".local/share/velody/support.db"))
KINDS = ("said", "asked", "song")  # talk of the people there, words for Velody, the words of a song that plays
DAY_S = 86400
WORTH_CHARS = 60  # with less said than this there is nothing to sum up

SCHEMA = """
CREATE TABLE IF NOT EXISTS modes (device TEXT PRIMARY KEY, is_on INTEGER NOT NULL, situation TEXT NOT NULL DEFAULT '', hint TEXT NOT NULL DEFAULT '', at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS records (id TEXT PRIMARY KEY, device TEXT NOT NULL, began REAL NOT NULL, ended REAL, last REAL NOT NULL, situation TEXT NOT NULL DEFAULT '',
    hint TEXT NOT NULL DEFAULT '', title TEXT NOT NULL DEFAULT '', summary TEXT NOT NULL DEFAULT '', summed INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS lines (id INTEGER PRIMARY KEY AUTOINCREMENT, record TEXT NOT NULL, at REAL NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS cards (id TEXT PRIMARY KEY, record TEXT NOT NULL, at REAL NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, text TEXT NOT NULL DEFAULT '',
    form TEXT NOT NULL DEFAULT '', outcome TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS lines_of ON lines(record, id);
CREATE INDEX IF NOT EXISTS cards_of ON cards(record, at);
CREATE TABLE IF NOT EXISTS days (device TEXT NOT NULL, since REAL NOT NULL, upto INTEGER NOT NULL, at REAL NOT NULL, summary TEXT NOT NULL, PRIMARY KEY (device, since));
CREATE INDEX IF NOT EXISTS records_last ON records(last);
"""


class Store:
    def __init__(self, path: str | os.PathLike | None = None):
        self.path = Path(path or PATH)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.path.touch(mode=0o600)  # what people have said is nobody else's
        with self._open() as db:
            db.execute("PRAGMA journal_mode=WAL")
            db.executescript(SCHEMA)

    @contextmanager
    def _open(self) -> Iterator[sqlite3.Connection]:
        db = sqlite3.connect(self.path, timeout=10)
        db.row_factory = sqlite3.Row
        try:
            with db:
                yield db
        finally:
            db.close()

    # ------------------------------------------------- the mode of a phone

    def mode(self, device: str) -> dict:
        """Whether it is on for this phone, and what is known of where he is. It outlives the line and the gateway: a phone that comes back in a meeting is still silent."""
        with self._open() as db:
            row = db.execute("SELECT is_on, situation, hint FROM modes WHERE device = ?", (device,)).fetchone()
        return {"on": bool(row["is_on"]), "situation": row["situation"], "hint": row["hint"]} if row else {"on": False, "situation": "", "hint": ""}

    def set_mode(self, device: str, on: bool, situation: str = "", hint: str = "") -> None:
        with self._open() as db:
            db.execute("INSERT INTO modes VALUES (?,?,?,?,?) ON CONFLICT(device) DO UPDATE SET is_on=excluded.is_on, situation=excluded.situation, hint=excluded.hint, at=excluded.at",
                       (device, int(on), situation, hint, time.time()))

    # --------------------------------------------------------- one record

    def begin(self, device: str, at: float) -> str:
        record = uuid.uuid4().hex[:12]
        with self._open() as db:
            db.execute("INSERT INTO records (id, device, began, last) VALUES (?,?,?,?)", (record, device, at, at))
        return record

    def open_record(self, device: str, since: float) -> str | None:
        """The record that goes on: the last one of this phone, if it was not ended and somebody has spoken since ``since``."""
        with self._open() as db:
            row = db.execute("SELECT id FROM records WHERE device = ? AND ended IS NULL AND last >= ? ORDER BY last DESC LIMIT 1", (device, since)).fetchone()
        return row["id"] if row else None

    def unfinished(self, device: str, since: float) -> list[str]:
        """The records that nobody has ended, and those of the time after ``since`` that still lack their summary, the oldest first."""
        with self._open() as db:
            return [row["id"] for row in db.execute("SELECT id FROM records WHERE device = ? AND (ended IS NULL OR summary = '' AND ended >= ?) ORDER BY last", (device, since))]

    def line(self, record: str, at: float, text: str, kind: str = "said") -> int:
        if kind not in KINDS:
            raise ValueError(f"no such kind of line: {kind!r}")
        with self._open() as db:
            line = db.execute("INSERT INTO lines (record, at, kind, text) VALUES (?,?,?,?)", (record, at, kind, text)).lastrowid
            db.execute("UPDATE records SET last = MAX(last, ?) WHERE id = ?", (at, record))
        return int(line or 0)

    def place(self, record: str, situation: str, hint: str) -> None:
        with self._open() as db:
            db.execute("UPDATE records SET situation = ?, hint = ? WHERE id = ?", (situation, hint, record))

    def card(self, record: str, card: dict) -> None:
        """Keeps a card as it was laid down."""
        with self._open() as db:
            db.execute("INSERT INTO cards (id, record, at, kind, title, text) VALUES (?,?,?,?,?,?)",
                       (card["id"], record, card.get("at") or time.time(), card["kind"], card["title"], card.get("text", "")))

    def drawn(self, card: str, form: dict) -> None:
        """The form it has got (``stage/cards.py``)."""
        with self._open() as db:
            db.execute("UPDATE cards SET form = ? WHERE id = ?", (json.dumps(form, ensure_ascii=False), card))

    def withdraw(self, card: str) -> None:
        """It was never shown: nothing was found for it."""
        with self._open() as db:
            db.execute("DELETE FROM cards WHERE id = ?", (card,))

    def outcome(self, card: str, how: str) -> None:
        """What he did with it: "kept", "away" (put away before it could be read) or "read". The first two are his own doing and are not overwritten by the last."""
        with self._open() as db:
            db.execute("UPDATE cards SET outcome = ? WHERE id = ? AND (outcome = '' OR ? <> 'read')", (how, card, how))

    def outcomes(self, since: float) -> dict[str, dict[str, int]]:
        """For every kind of card, how often he did what with it."""
        counts: dict[str, dict[str, int]] = {}
        with self._open() as db:
            for row in db.execute("SELECT kind, outcome, COUNT(*) AS n FROM cards WHERE at >= ? AND outcome <> '' GROUP BY kind, outcome", (since,)):
                counts.setdefault(row["kind"], {})[row["outcome"]] = row["n"]
        return counts

    def end(self, record: str) -> bool:
        """Ends a record with its last word; one in which nobody has said anything is gone. Returns whether there is something in it."""
        with self._open() as db:
            if not db.execute("SELECT 1 FROM lines WHERE record = ? LIMIT 1", (record,)).fetchone():
                db.execute("DELETE FROM cards WHERE record = ?", (record,))
                db.execute("DELETE FROM records WHERE id = ?", (record,))
                return False
            db.execute("UPDATE records SET ended = COALESCE(ended, last) WHERE id = ?", (record,))
        return True

    def summarise(self, record: str, title: str, summary: dict, upto: int) -> None:
        """``upto``: the last line that is in it."""
        with self._open() as db:
            db.execute("UPDATE records SET title = ?, summary = ?, summed = ? WHERE id = ?", (title, json.dumps(summary, ensure_ascii=False), upto, record))

    # ------------------------------------------------------------- reading

    def lines(self, record: str, after: int = 0, limit: int = 20000) -> list[dict]:
        with self._open() as db:
            rows = db.execute("SELECT id, at, kind, text FROM lines WHERE record = ? AND id > ? ORDER BY id LIMIT ?", (record, after, limit)).fetchall()
        return [dict(row) for row in rows]

    def record(self, record: str, after: int = 0) -> dict | None:
        """All of one record; of its lines only those after line ``after``."""
        with self._open() as db:
            head = db.execute("SELECT * FROM records WHERE id = ?", (record,)).fetchone()
            if head is None:
                return None
            cards = db.execute("SELECT id, at, kind, title, text, form, outcome FROM cards WHERE record = ? ORDER BY at", (record,)).fetchall()
        return {**self._head(head), "lines": self.lines(record, after), "cards": [{**dict(card), "form": json.loads(card["form"]) if card["form"] else None} for card in cards]}

    def records(self, device: str = "", words: str = "", limit: int = 60, before: float | None = None, since: float | None = None) -> list[dict]:
        """The latest first; with ``words`` only those in which all of them occur, somewhere in the title, the summary or what was said. ``before``: only those whose
        last word is older than that. ``since``: only those that began in the day from then on."""
        where, given = ["EXISTS (SELECT 1 FROM lines WHERE record = r.id)"], []
        if device:
            where.append("r.device = ?")
            given.append(device)
        if before is not None:
            where.append("r.last < ?")
            given.append(before)
        if since is not None:
            where.append("r.began >= ? AND r.began < ?")
            given += [since, since + DAY_S]
        for word in words.split():
            like = "%" + word.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
            where.append("(r.title LIKE ? ESCAPE '\\' OR r.summary LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM lines WHERE record = r.id AND text LIKE ? ESCAPE '\\'))")
            given += [like] * 3
        with self._open() as db:
            rows = db.execute(f"SELECT r.*, (SELECT COUNT(*) FROM lines WHERE record = r.id) AS said, (SELECT text FROM lines WHERE record = r.id ORDER BY id LIMIT 1) AS first "
                              f"FROM records r WHERE {' AND '.join(where)} ORDER BY r.last DESC LIMIT ?", (*given, limit)).fetchall()
        return [{**self._head(row), "said": row["said"], "first": row["first"]} for row in rows]

    def day(self, device: str, since: float) -> dict:
        """The day that begins at ``since``, midnight where his phone is: its records, the first first, the account that was written of it (``summary``), whether enough was
        said for one (``worth``) and whether more has been said than is in it (``stale``)."""
        records = sorted(self.records(device, limit=-1, since=since), key=lambda record: record["began"])
        with self._open() as db:
            said = db.execute("SELECT COALESCE(SUM(LENGTH(l.text)), 0) AS chars, COALESCE(MAX(l.id), 0) AS upto FROM records r JOIN lines l ON l.record = r.id "
                              "WHERE r.device = ? AND r.began >= ? AND r.began < ? AND l.kind <> 'song'", (device, since, since + DAY_S)).fetchone()
            row = db.execute("SELECT upto, at, summary FROM days WHERE device = ? AND since = ?", (device, since)).fetchone()
        worth = said["chars"] >= WORTH_CHARS
        summary = {**json.loads(row["summary"]), "at": row["at"]} if row else None
        return {"records": records, "summary": summary, "worth": worth, "stale": worth and said["upto"] > (row["upto"] if row else 0)}

    def keep_day(self, device: str, since: float, upto: int, summary: dict, records: list[str]) -> bool:
        """The account of one day, written from ``records`` up to line ``upto``; not kept when one of them has been forgotten meanwhile."""
        with self._open() as db:
            db.execute("BEGIN IMMEDIATE")
            if db.execute(f"SELECT COUNT(*) FROM records WHERE id IN ({','.join('?' * len(records))})", records).fetchone()[0] != len(records):
                return False
            db.execute("INSERT OR REPLACE INTO days VALUES (?,?,?,?,?)", (device, since, upto, time.time(), json.dumps(summary, ensure_ascii=False)))
        return True

    def newer_lines(self, after: int, limit: int = 500) -> list[dict]:
        """What was said after line ``after``, in every record: for the memory (``recall.py``)."""
        with self._open() as db:
            rows = db.execute("SELECT id, record, at, kind, text FROM lines WHERE id > ? AND kind <> 'song' ORDER BY id LIMIT ?", (after, limit)).fetchall()
        return [dict(row) for row in rows]

    def forget(self, record: str) -> bool:
        """Takes a record away, and with it the account of its day."""
        with self._open() as db:
            db.execute("DELETE FROM days WHERE EXISTS (SELECT 1 FROM records r WHERE r.id = ? AND r.device = days.device AND r.began >= days.since AND r.began < days.since + ?)",
                       (record, DAY_S))
            for table in ("lines", "cards"):
                db.execute(f"DELETE FROM {table} WHERE record = ?", (record,))
            return db.execute("DELETE FROM records WHERE id = ?", (record,)).rowcount > 0

    @staticmethod
    def _head(row: sqlite3.Row) -> dict:
        head = {key: row[key] for key in ("id", "device", "began", "ended", "last", "situation", "hint", "title", "summed")}
        return {**head, "summary": json.loads(row["summary"]) if row["summary"] else None}
