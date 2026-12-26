"""Server-side memory and personalization store for Velody.

Everything the boss says and Velody answers is kept on the workstation in a
private SQLite database and distilled into a profile (facts, speaking style,
suggestions) that makes Velody more personal over time. The same database is his
archive: what was said and what he handed over, by day (``archive``).
"""

from __future__ import annotations

import json
import os
import re
import sqlite3
import time
from collections import Counter
from contextlib import contextmanager
from datetime import date, datetime, timedelta
from datetime import time as day_time
from pathlib import Path
from typing import Any, Callable, Iterator

DEFAULT_DB_PATH = Path(os.environ.get("VELODY_MEMORY_DB") or Path.home() / ".local/share/velody/memory.db")

ROLES = ("user", "assistant", "system")
FACT_KINDS = ("identity", "preference", "habit", "relationship", "project", "schedule")
SUGGESTION_STATUSES = ("new", "offered", "accepted", "dismissed")

ROLE_LABELS = {"user": "보스", "assistant": "벨로디", "system": "시스템"}

TASK_STATES = {"working": "하는 중", "done": "끝났다", "failed": "끝내지 못했다", "stopped": "보스가 멈췄다"}
ANSWERED_S = 180  # an answer so long after his words belongs to something else
ARCHIVE_ROWS = 2000  # of the newest turns or tasks of a period so many are looked at
ARCHIVE_WORDS = {"대화", "얘기", "이야기", "내용", "저장", "보관", "보관함", "팟캐스트", "맡긴", "일들"}  # they name the archive itself, and nothing in it
PAGE_ROWS = 60  # of each kind so many stand on the page of the archive
_WEEKDAYS = "월화수목금토일"

FACT_LABELS = {
    "identity": "보스 정보",
    "preference": "선호",
    "habit": "습관",
    "relationship": "관계",
    "project": "프로젝트",
    "schedule": "일정",
}

HANGUL_STOPWORDS = {
    "그래서", "그리고", "하지만", "그러니까", "그런데", "근데", "그래", "그냥",
    "진짜", "정말", "너무", "아주", "매우", "조금", "좀더", "오늘", "지금", "아까",
    "나중", "먼저", "다시", "이제", "해줘", "할게", "해서", "해요", "합니다", "있어",
    "없어", "뭐야", "뭐지", "어떤", "이런", "그런", "저런", "모든", "하나", "둘째",
    "대해", "위해", "통해", "때문", "정도", "이번", "다음", "지난", "제발", "아니",
    "맞아", "좋아", "같아", "싶어", "할래", "해야", "되는", "거야", "거지", "건데",
    "이랑", "저랑", "그랑", "에서", "으로", "처럼", "보다", "마다", "부터", "까지",
    "한테", "에게", "이나", "거나", "제가", "저는", "나는", "내가", "우리", "너는",
    "네가", "이거", "그거", "저거", "이게", "그게", "저게", "여기", "거기", "저기",
    "하는", "하고", "하면", "해라", "이다", "있다", "없다", "같은", "다른", "가장",
    "지금은", "오늘은", "그때", "이걸", "그걸", "저걸", "이번에", "혹시", "일단",
    "약간", "거의", "계속", "항상", "자주", "가끔", "이미", "아직", "벌써", "같이",
    "함께", "혼자", "서로", "다른거", "무슨", "누구", "어디", "언제", "어떻게",
}

ASCII_STOPWORDS = {
    "the", "and", "for", "you", "are", "but", "not", "was", "were", "this", "that",
    "with", "have", "has", "had", "from", "they", "them", "then", "than", "there",
    "here", "what", "when", "where", "which", "who", "how", "why", "can", "will",
    "just", "like", "also", "into", "your", "our", "its", "about", "been", "would",
    "could", "should", "yeah", "okay", "yes", "all", "any", "some", "one", "two",
    "out", "off", "now", "let", "get", "got", "use", "using", "make", "made", "did",
    "does", "doing", "very", "too", "more", "most", "much", "many", "such", "only",
}

_HANGUL_TOKEN_RE = re.compile(r"[가-힣]{2,}")
_ASCII_TOKEN_RE = re.compile(r"[A-Za-z][A-Za-z0-9_]*")

_TERM_CLEAN_CHARS = " \t\r\n,.;:!?~…'\"“”‘’()[]{}"

# Spoken corrections: "X가 아니라 Y", "Y라고 했잖아 X 말고", "X 말고 Y".
_NOT_X_BUT_Y_RE = re.compile(
    r"([^\s,.;:!?\"'“”‘’]+?)\s*(?:이|가)?\s*(?:아니라|아니고|아니라서)\s*,?\s*"
    r"([^\s,.;:!?\"'“”‘’]+)"
)
_SAID_RIGHT_WRONG_ALTERNATIVE_RE = re.compile(
    r"([^\s,.;:!?\"'“”‘’]+?)\s*(?:이라고|라고)\s*했(?:잖아요?|었어|어|는데|다)?\s*,?\s*"
    r"([^\s,.;:!?\"'“”‘’]+?)\s*(?:은|는|이|가|을|를)?\s*말고"
)
_NOT_WRONG_BUT_RIGHT_RE = re.compile(
    r"([^\s,.;:!?\"'“”‘’]+?)\s*(?:은|는|이|가|을|를)?\s*말고\s*,?\s*"
    r"([^\s,.;:!?\"'“”‘’]+)"
)
_TERMINAL_ENDING_RE = re.compile(
    r"(?:이라고|라고|입니다|이에요|예요|이야|야|다|요)$"
)

_SECRET_PATTERNS = (
    re.compile(r"sk-[A-Za-z0-9_-]{4,}"),
    re.compile(r"ghp_[A-Za-z0-9]{4,}"),
    re.compile(r"\bxox[a-z0-9-]{2,}", re.IGNORECASE),
    re.compile(r"\bAKIA[0-9A-Z]{8,}"),
    re.compile(r"\b[0-9a-fA-F]{40,}\b"),
    re.compile(r"비밀\s*번호"),
    re.compile(r"(?i)\b(?:password|passwd|api[_-]?key|secret[_-]?key|access[_-]?token)\b\s*[:=]"),
)

_DISTILL_PROMPT = """너는 사용자의 음성 비서 '벨로디'의 장기 기억 정리 담당이다.
대화에서 오래 기억할 만한 사실(facts), 사용자의 말투(style), 도움이 될 제안(suggestions)을 뽑아라.
반드시 설명이나 코드 펜스 없이 아래 형식의 JSON 객체 하나만 한국어로 출력하라.
{"facts":[{"key":"영문_소문자_키","value":"값","kind":"identity|preference|habit|relationship|project|schedule","confidence":0.0,"evidence":"근거가 된 원문"}],
 "style":{"speech":"말투","length":"답변 길이 선호","tone":"분위기"},
 "suggestions":[{"text":"사용자에게 제안할 말","reason":"제안 이유"}]}
규칙:
- 이미 있는 사실(current_facts)과 겹치면 더 정확한 값으로 갱신하라.
- 비밀번호, 토큰, API 키 같은 민감 정보는 fact, style, suggestion 어디에도 저장하지 마라.
- 확실하지 않으면 facts에 넣지 마라. 없으면 빈 배열/빈 객체로 두라."""


def _extract_terms(text: str) -> list[str]:
    terms: list[str] = []
    for match in _HANGUL_TOKEN_RE.finditer(text):
        term = match.group(0)
        if term not in HANGUL_STOPWORDS:
            terms.append(term)
    for match in _ASCII_TOKEN_RE.finditer(text):
        term = match.group(0)
        if len(term) >= 3 and term.lower() not in ASCII_STOPWORDS:
            terms.append(term)
    return terms


def is_secret(text: Any) -> bool:
    """Whether there is a password, a token or a key in ``text``."""
    if not text:
        return False
    s = str(text)
    return any(p.search(s) for p in _SECRET_PATTERNS)


def _clean_term(term: str) -> str:
    term = term.strip(_TERM_CLEAN_CHARS)
    term = _TERMINAL_ENDING_RE.sub("", term)
    return term.strip(_TERM_CLEAN_CHARS)


def _detect_correction(text: str) -> tuple[str, str] | None:
    if not text:
        return None
    for regex, reverse in (
        (_SAID_RIGHT_WRONG_ALTERNATIVE_RE, True),
        (_NOT_X_BUT_Y_RE, False),
        (_NOT_WRONG_BUT_RIGHT_RE, False),
    ):
        match = regex.search(text.strip())
        if not match:
            continue
        first = _clean_term(match.group(1))
        second = _clean_term(match.group(2))
        wrong, right = (second, first) if reverse else (first, second)
        if wrong and right and wrong != right:
            return wrong, right
    return None


def _parse_json_object(raw: Any) -> dict | None:
    if isinstance(raw, dict):
        return raw
    if not isinstance(raw, str):
        return None
    text = raw.strip()
    if text.startswith("```"):
        text = re.sub(r"^```[A-Za-z0-9_-]*\s*", "", text)
        text = re.sub(r"\s*```$", "", text)
    try:
        data = json.loads(text)
    except (json.JSONDecodeError, TypeError):
        return None
    return data if isinstance(data, dict) else None


def _fit_lines(lines: list[str], max_chars: int) -> str:
    if max_chars <= 0:
        return ""
    out: list[str] = []
    used = 0
    for line in lines:
        if not line:
            continue
        sep = 1 if out else 0
        remaining = max_chars - used - sep
        if remaining <= 0:
            break
        if len(line) <= remaining:
            out.append(line)
            used += sep + len(line)
            continue
        out.append(line[:remaining])
        break
    return "\n".join(out)


def period(when: str, today: date) -> tuple[float, float, str]:
    """(from, up to but not including, what she calls it) of a spoken period; "" is everything. ``ValueError`` for one that is not known."""
    said = (when or "").replace(" ", "")
    if said in ("", "전체", "전부"):
        return 0.0, datetime.combine(today + timedelta(1), day_time()).timestamp(), "전체"
    monday, first = today - timedelta(today.weekday()), today.replace(day=1)
    days_ago = {"오늘": 0, "어제": 1, "그제": 2, "그저께": 2}
    if said in days_ago:
        start = end = today - timedelta(days_ago[said])
    elif said == "이번주":
        start, end = monday, today
    elif said == "지난주":
        start, end = monday - timedelta(7), monday - timedelta(1)
    elif said == "이번달":
        start, end = first, today
    elif said == "지난달":
        start, end = (first - timedelta(1)).replace(day=1), first - timedelta(1)
    elif len(said) == 3 and said.endswith("요일") and said[0] in _WEEKDAYS:
        start = end = today - timedelta((today.weekday() - _WEEKDAYS.index(said[0])) % 7)
    elif found := re.fullmatch(r"(?:(\d{4})[-년.])?(\d{1,2})[-월.](\d{1,2})일?", said):
        year, month, day = (int(n) if n else 0 for n in found.groups())
        start = date(year or today.year, month, day)
        if not year and start > today:
            start = start.replace(year=start.year - 1)
        end = start
    else:
        raise ValueError(f"unknown period: {when!r}")
    return datetime.combine(start, day_time()).timestamp(), datetime.combine(end + timedelta(1), day_time()).timestamp(), when.strip()


def _day_and_time(ts: float) -> str:
    return f"{datetime.fromtimestamp(ts):%m-%d %H:%M}"

def _talks(turns: list) -> list[list]:
    """[id, time, his words, hers] of every exchange in ``turns`` (the newest first), the oldest first."""
    talks: list[list] = []
    for row in reversed(turns):
        if row["role"] == "user":
            talks.append([row["id"], row["ts"], row["text"], ""])
        elif talks and row["ts"] - talks[-1][1] < ANSWERED_S:
            talks[-1][3] = f"{talks[-1][3]} {row['text']}".lstrip()
    return talks


class Memory:
    def __init__(self, db_path: str | os.PathLike[str] | None = None, llm: Callable | None = None) -> None:
        path = Path(db_path).expanduser() if db_path is not None else DEFAULT_DB_PATH
        self.db_path = path
        self.llm = llm
        self._hushed = 0.0  # until when nothing Velody says is kept
        path.parent.mkdir(parents=True, exist_ok=True)
        os.chmod(path.parent, 0o700)
        self._init_db()
        os.chmod(path, 0o600)

    @contextmanager
    def _connect(self) -> Iterator[sqlite3.Connection]:
        conn = sqlite3.connect(self.db_path, timeout=10)
        conn.row_factory = sqlite3.Row
        try:
            yield conn
            conn.commit()
        except Exception:
            conn.rollback()
            raise
        finally:
            conn.close()

    def _init_db(self) -> None:
        with self._connect() as conn:
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS turns (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts INTEGER NOT NULL,
                    session TEXT NOT NULL DEFAULT '',
                    role TEXT NOT NULL CHECK(role IN ('user','assistant','system')),
                    text TEXT NOT NULL,
                    source TEXT NOT NULL DEFAULT 'voice',
                    processed INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS facts (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    confidence REAL NOT NULL,
                    evidence TEXT NOT NULL DEFAULT '',
                    updated_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS vocab (
                    term TEXT PRIMARY KEY,
                    count INTEGER NOT NULL,
                    last_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS corrections (
                    wrong TEXT PRIMARY KEY,
                    right TEXT NOT NULL,
                    count INTEGER NOT NULL,
                    updated_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS style (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL,
                    updated_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS suggestions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts INTEGER NOT NULL,
                    text TEXT NOT NULL,
                    reason TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL CHECK(status IN ('new','offered','accepted','dismissed'))
                );
                CREATE INDEX IF NOT EXISTS idx_turns_processed ON turns(processed, id);
                CREATE INDEX IF NOT EXISTS idx_turns_ts ON turns(ts);
                CREATE TABLE IF NOT EXISTS tasks (
                    job TEXT PRIMARY KEY,
                    ts REAL NOT NULL,
                    ended REAL NOT NULL,
                    order_text TEXT NOT NULL,
                    state TEXT NOT NULL,
                    result TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS task_files (job TEXT NOT NULL, n INTEGER NOT NULL, path TEXT NOT NULL, PRIMARY KEY (job, n));
                CREATE TABLE IF NOT EXISTS looked (device TEXT PRIMARY KEY, ts REAL NOT NULL);
                """
            )

    # -- recording -------------------------------------------------------

    def hush(self, seconds: float) -> None:
        """Velody tells him what stands in his mail, his calendar or his files: of what she says from now on nothing is kept for a while."""
        self._hushed = max(self._hushed, time.time() + seconds)

    def record(self, role: str, text: str, session: str, source: str = "voice") -> int:
        if role not in ROLES:
            raise ValueError(f"invalid role: {role!r}")
        text = (text or "").strip()
        if not text or role == "assistant" and time.time() < self._hushed:
            return 0
        now = int(time.time())
        with self._connect() as conn:
            cur = conn.execute(
                "INSERT INTO turns (ts, session, role, text, source, processed) VALUES (?,?,?,?,?,0)",
                (now, session or "", role, text, source or "voice"),
            )
            turn_id = int(cur.lastrowid or 0)
            if role == "user":
                counts = Counter(_extract_terms(text))
                for term, n in counts.items():
                    conn.execute(
                        "INSERT INTO vocab (term, count, last_ts) VALUES (?,?,?) "
                        "ON CONFLICT(term) DO UPDATE SET count = count + excluded.count, "
                        "last_ts = excluded.last_ts",
                        (term, n, now),
                    )
        return turn_id

    # -- corrections -----------------------------------------------------

    def learn_correction(self, wrong: str, right: str) -> None:
        wrong = (wrong or "").strip()
        right = (right or "").strip()
        if not wrong or not right or wrong == right:
            return
        now = int(time.time())
        with self._connect() as conn:
            if conn.execute("SELECT 1 FROM corrections WHERE wrong = right AND wrong IN (?,?)", (wrong, right)).fetchone():
                return  # he has said that both are words of his (``apply_corrections``)
            conn.execute(
                "INSERT INTO corrections (wrong, right, count, updated_ts) VALUES (?,?,1,?) "
                "ON CONFLICT(wrong) DO UPDATE SET right = excluded.right, "
                "count = count + 1, updated_ts = excluded.updated_ts",
                (wrong, right, now),
            )

    def apply_corrections(self, text: str) -> str:
        if not text:
            return text or ""
        with self._connect() as conn:
            if (said := _detect_correction(text)) is not None:
                # "송영주 말고 홍영주", after 홍영주 was learned to be 송영주: both exist, and neither stands for the other from now on.
                conn.execute("UPDATE corrections SET right = wrong WHERE wrong = ? AND right = ?", (said[1], said[0]))
            rows = conn.execute("SELECT wrong, right FROM corrections").fetchall()
        pairs = sorted(((r["wrong"], r["right"]) for r in rows), key=lambda p: len(p[0]), reverse=True)
        result = text
        for wrong, right in pairs:
            if not wrong or not right or wrong == right:
                continue
            if wrong.isascii():
                pattern = re.compile(
                    r"(?<![A-Za-z0-9_])" + re.escape(wrong) + r"(?![A-Za-z0-9_])",
                    re.IGNORECASE,
                )
                result = pattern.sub(lambda _m, r=right: r, result)
            elif len(wrong) >= 2:
                result = result.replace(wrong, right)
        return result

    def detect_correction(self, text: str) -> tuple[str, str] | None:
        return _detect_correction(text)

    # -- distillation ----------------------------------------------------

    def distill(self, max_turns: int = 60) -> dict:
        result: dict[str, Any] = {"ok": False, "turns": 0, "facts": 0, "style": 0, "suggestions": 0}
        if self.llm is None:
            result["reason"] = "no_llm"
            return result
        if max_turns <= 0:
            result["ok"] = True
            return result

        with self._connect() as conn:
            # Only his own words tell something about him: Velody's lines repeat web pages, titles and other agents.
            rows = conn.execute(
                "SELECT id, role, text FROM turns WHERE processed = 0 AND role = 'user' ORDER BY id DESC LIMIT ?",
                (int(max_turns),),
            ).fetchall()
            rows = list(reversed(rows))
            if not rows:
                result["ok"] = True
                return result
            facts_rows = conn.execute(
                "SELECT key, value, kind, confidence, evidence FROM facts ORDER BY key"
            ).fetchall()

        prompt_payload = {
            "current_facts": [dict(r) for r in facts_rows],
            "turns": [{"role": r["role"], "text": r["text"]} for r in rows],
        }
        messages = [
            {"role": "system", "content": _DISTILL_PROMPT},
            {"role": "user", "content": json.dumps(prompt_payload, ensure_ascii=False)},
        ]
        try:
            raw = self.llm(messages, True)
        except Exception as exc:  # keep the store intact on gateway failures
            result["error"] = str(exc)
            return result
        data = _parse_json_object(raw)
        if data is None:
            result["error"] = "invalid_json"
            return result

        now = int(time.time())
        counts = {"facts": 0, "style": 0, "suggestions": 0}
        with self._connect() as conn:
            facts_out = data.get("facts")
            if isinstance(facts_out, list):
                for item in facts_out:
                    if not isinstance(item, dict):
                        continue
                    key = str(item.get("key") or "").strip()
                    value = item.get("value")
                    if not isinstance(value, str):
                        continue
                    value = value.strip()
                    if not key or not value:
                        continue
                    evidence = item.get("evidence")
                    evidence = evidence.strip() if isinstance(evidence, str) else ""
                    if is_secret(key) or is_secret(value) or is_secret(evidence):
                        continue
                    kind = item.get("kind")
                    if kind not in FACT_KINDS:
                        kind = "preference"
                    try:
                        confidence = float(item.get("confidence", 0.5))
                    except (TypeError, ValueError):
                        confidence = 0.5
                    confidence = max(0.0, min(1.0, confidence))
                    existing = conn.execute(
                        "SELECT value, confidence, evidence FROM facts WHERE key = ?", (key,)
                    ).fetchone()
                    if existing is None:
                        conn.execute(
                            "INSERT INTO facts (key, value, kind, confidence, evidence, updated_ts) "
                            "VALUES (?,?,?,?,?,?)",
                            (key, value, kind, confidence, evidence, now),
                        )
                        counts["facts"] += 1
                    elif confidence > float(existing["confidence"]):
                        kept_evidence = evidence or existing["evidence"]
                        conn.execute(
                            "UPDATE facts SET value = ?, kind = ?, confidence = ?, evidence = ?, "
                            "updated_ts = ? WHERE key = ?",
                            (value, kind, confidence, kept_evidence, now, key),
                        )
                        counts["facts"] += 1

            style_out = data.get("style")
            if isinstance(style_out, dict):
                for key, value in style_out.items():
                    key = str(key).strip()
                    if not isinstance(value, str):
                        continue
                    value = value.strip()
                    if not key or not value or is_secret(value):
                        continue
                    conn.execute(
                        "INSERT INTO style (key, value, updated_ts) VALUES (?,?,?) "
                        "ON CONFLICT(key) DO UPDATE SET value = excluded.value, "
                        "updated_ts = excluded.updated_ts",
                        (key, value, now),
                    )
                    counts["style"] += 1

            suggestions_out = data.get("suggestions")
            if isinstance(suggestions_out, list):
                for item in suggestions_out:
                    if not isinstance(item, dict):
                        continue
                    text = item.get("text")
                    if not isinstance(text, str):
                        continue
                    text = text.strip()
                    reason = item.get("reason")
                    reason = reason.strip() if isinstance(reason, str) else ""
                    if not text or is_secret(text) or is_secret(reason):
                        continue
                    dup = conn.execute(
                        "SELECT 1 FROM suggestions WHERE text = ? AND status IN ('new','offered')",
                        (text,),
                    ).fetchone()
                    if dup:
                        continue
                    conn.execute(
                        "INSERT INTO suggestions (ts, text, reason, status) VALUES (?,?,?,'new')",
                        (now, text, reason),
                    )
                    counts["suggestions"] += 1

            ids = [int(r["id"]) for r in rows]
            placeholders = ",".join("?" * len(ids))
            conn.execute(f"UPDATE turns SET processed = 1 WHERE id IN ({placeholders})", ids)

        result.update(ok=True, turns=len(rows), **counts)
        return result

    # -- context building ------------------------------------------------

    def card_context(self, max_chars: int = 900, topics: bool = True) -> str:
        """What Velody knows about the boss. ``topics=False`` leaves out the last requests: the
        gateway carries those itself, labelled as already handled."""
        with self._connect() as conn:
            facts = conn.execute(
                "SELECT key, value, kind, confidence, evidence FROM facts "
                "ORDER BY confidence DESC, updated_ts DESC, key ASC"
            ).fetchall()
            style_rows = conn.execute(
                "SELECT key, value FROM style ORDER BY key ASC"
            ).fetchall()
            vocab_rows = conn.execute(
                "SELECT term FROM vocab ORDER BY count DESC, last_ts DESC, term ASC LIMIT 15"
            ).fetchall()
            topic_rows = conn.execute(
                "SELECT text FROM turns WHERE role = 'user' ORDER BY id DESC LIMIT 3"
            ).fetchall()

        lines: list[str] = []
        identity = [f for f in facts if f["kind"] == "identity"]
        if identity:
            name_value = None
            call_value = None
            generic: list[str] = []
            for f in identity:
                if f["key"] in ("name", "이름", "본명") and name_value is None:
                    name_value = f["value"]
                elif f["key"] in ("call", "호칭", "별명", "nickname") and call_value is None:
                    call_value = f["value"]
                else:
                    generic.append(f["value"])
            parts = []
            if name_value:
                parts.append(name_value)
            if call_value:
                parts.append(f"호칭: {call_value}")
            parts.extend(generic)
            if parts:
                lines.append("보스: " + ", ".join(parts))

        if style_rows:
            ordered_keys = ["speech", "length", "tone"]
            style_map = {r["key"]: r["value"] for r in style_rows}
            values = [style_map[k] for k in ordered_keys if k in style_map]
            values.extend(v for k, v in style_map.items() if k not in ordered_keys)
            if values:
                lines.append("말투: " + ", ".join(values))

        preferences = [f for f in facts if f["kind"] == "preference"]
        if preferences:
            lines.append("선호: " + ", ".join(f"{f['key']}={f['value']}" for f in preferences))

        projects = [f for f in facts if f["kind"] == "project"]
        if projects:
            lines.append("프로젝트: " + ", ".join(f"{f['key']}={f['value']}" for f in projects))

        if vocab_rows:
            lines.append("자주 쓰는 용어: " + ", ".join(r["term"] for r in vocab_rows))

        if topic_rows and topics:
            topics = []
            for r in reversed(topic_rows):
                snippet = " ".join(r["text"].split())
                if len(snippet) > 40:
                    snippet = snippet[:40] + "…"
                topics.append(snippet)
            lines.append("최근 대화 주제: " + " / ".join(topics))

        return _fit_lines(lines, max_chars)

    def agent_context(self, max_chars: int = 3000) -> str:
        with self._connect() as conn:
            facts = conn.execute(
                "SELECT key, value, kind, confidence, evidence FROM facts "
                "ORDER BY confidence DESC, updated_ts DESC, key ASC"
            ).fetchall()
            style_rows = conn.execute(
                "SELECT key, value FROM style ORDER BY key ASC"
            ).fetchall()
            correction_rows = conn.execute(
                "SELECT wrong, right, count FROM corrections ORDER BY count DESC, wrong ASC"
            ).fetchall()
            suggestion_rows = conn.execute(
                "SELECT text, reason FROM suggestions WHERE status IN ('new','offered') ORDER BY id ASC"
            ).fetchall()

        lines: list[str] = []
        for kind in FACT_KINDS:
            kind_facts = [f for f in facts if f["kind"] == kind]
            if not kind_facts:
                continue
            lines.append(f"[{FACT_LABELS[kind]}]")
            for f in kind_facts:
                line = f"- {f['key']}: {f['value']} (확신도 {float(f['confidence']):.2f}"
                if f["evidence"]:
                    line += f", 근거: {f['evidence']}"
                lines.append(line + ")")

        if style_rows:
            lines.append("[말투]")
            for r in style_rows:
                lines.append(f"- {r['key']}: {r['value']}")

        if correction_rows:
            lines.append("[교정]")
            for r in correction_rows:
                lines.append(f"- {r['wrong']} → {r['right']} ({r['count']}회)")

        if suggestion_rows:
            lines.append("[제안]")
            for r in suggestion_rows:
                line = f"- {r['text']}"
                if r["reason"]:
                    line += f" (이유: {r['reason']})"
                lines.append(line)

        return _fit_lines(lines, max_chars)

    def recent_transcript(self, max_chars: int = 1200) -> str:
        if max_chars <= 0:
            return ""
        with self._connect() as conn:
            rows = conn.execute(
                "SELECT role, text FROM turns ORDER BY id DESC LIMIT 500"
            ).fetchall()
        chosen: list[str] = []
        budget = max_chars
        for row in rows:
            label = ROLE_LABELS.get(row["role"], row["role"])
            line = f"{label}: {row['text']}"
            sep = 1 if chosen else 0
            cost = len(line) + sep
            if cost <= budget:
                chosen.append(line)
                budget -= cost
                continue
            if not chosen:
                chosen.append(line[-max_chars:])
            break
        chosen.reverse()
        return "\n".join(chosen)

    # -- suggestions -----------------------------------------------------

    def pending_suggestions(self, limit: int = 3) -> list[dict]:
        with self._connect() as conn:
            rows = conn.execute(
                "SELECT id, ts, text, reason, status FROM suggestions "
                "WHERE status = 'new' ORDER BY id ASC LIMIT ?",
                (int(limit),),
            ).fetchall()
        return [dict(r) for r in rows]

    def mark_suggestion(self, suggestion_id: int, status: str) -> bool:
        if status not in SUGGESTION_STATUSES:
            raise ValueError(f"invalid suggestion status: {status!r}")
        with self._connect() as conn:
            cur = conn.execute(
                "UPDATE suggestions SET status = ? WHERE id = ?", (status, suggestion_id)
            )
            return cur.rowcount > 0

    # -- archive ---------------------------------------------------------

    def keep_task(self, job_id: str, order: str, state: str, at: float, ended: float = 0.0, result: str = "", files: list[str] = ()) -> None:
        """A piece of work he handed over, as it stands now. Lines of the result that hold a secret are left out, and an order that holds one is not kept.
        ``files``: where the documents it has placed for him are."""
        if is_secret(order):
            return
        result = "\n".join(line for line in result.splitlines() if not is_secret(line))
        with self._connect() as conn:
            conn.execute(
                "INSERT INTO tasks (job, ts, ended, order_text, state, result) VALUES (?,?,?,?,?,?) "
                "ON CONFLICT(job) DO UPDATE SET ended = excluded.ended, state = excluded.state, result = excluded.result",
                (job_id, at, ended, order, state, result),
            )
            conn.execute("DELETE FROM task_files WHERE job = ? AND n >= ?", (job_id, len(files)))
            conn.executemany("INSERT OR REPLACE INTO task_files (job, n, path) VALUES (?,?,?)", [(job_id, n, path) for n, path in enumerate(files)])

    def archive(self, since: float, until: float, about: str = "") -> dict:
        """What he and Velody have said to each other and what he handed over from ``since`` up to ``until``, the oldest first. What others said
        around him and what he touched on a button ("system") is none of it. ``about``: only what holds one of its words."""
        words = [word.lower() for word in _extract_terms(about) or about.split() if word not in ARCHIVE_WORDS]

        def meant(*texts: str) -> bool:
            return not words or any(word in text.lower() for word in words for text in texts)

        with self._connect() as conn:
            turns = conn.execute(
                "SELECT id, ts, role, text FROM turns WHERE role != 'system' AND ts >= ? AND ts < ? ORDER BY id DESC LIMIT ?",
                (since, until, ARCHIVE_ROWS),
            ).fetchall()
            tasks = conn.execute(
                "SELECT ts, order_text, state, result FROM tasks WHERE state != 'replaced' AND ts >= ? AND ts < ? ORDER BY ts DESC LIMIT ?",
                (since, until, ARCHIVE_ROWS),
            ).fetchall()
        return {
            "talks": [{"at": _day_and_time(ts), "boss": boss, "velody": velody} for _, ts, boss, velody in _talks(turns)
                      if meant(boss, velody) and not is_secret(boss) and not is_secret(velody)],
            "tasks": [{"at": _day_and_time(row["ts"]), "order": row["order_text"], "state": TASK_STATES.get(row["state"], row["state"]), "result": row["result"]}
                      for row in reversed(tasks) if meant(row["order_text"], row["result"])],
        }

    # -- the archive on the page -----------------------------------------

    def kept(self, words: str = "", limit: int = PAGE_ROWS) -> dict:
        """His archive for the page, the latest first: the work he has handed over and what was said. With ``words``, what holds all of them, however old."""
        wanted = words.lower().split()

        def holds(*texts: str) -> bool:
            text = " ".join(texts).lower()
            return all(word in text for word in wanted)

        looked_at = -1 if wanted else ARCHIVE_ROWS  # -1: all of them
        with self._connect() as conn:
            tasks = conn.execute("SELECT job, MAX(ts, ended) AS at, order_text, state, result FROM tasks WHERE state != 'replaced' ORDER BY at DESC LIMIT ?", (looked_at,)).fetchall()
            turns = conn.execute("SELECT id, ts, role, text FROM turns WHERE role != 'system' ORDER BY id DESC LIMIT ?", (looked_at,)).fetchall()
            names: dict[str, list[str]] = {}
            for row in conn.execute("SELECT job, path FROM task_files ORDER BY job, n"):
                names.setdefault(row["job"], []).append(Path(row["path"]).name)
        return {
            "tasks": [{"id": row["job"], "at": row["at"], "order": row["order_text"], "state": row["state"], "result": row["result"], "files": names.get(row["job"], [])}
                      for row in tasks if holds(row["order_text"], row["result"], *names.get(row["job"], []))][:limit],
            "talks": [{"id": turn, "at": ts, "boss": boss, "velody": velody} for turn, ts, boss, velody in reversed(_talks(turns))
                      if holds(boss, velody) and not is_secret(boss) and not is_secret(velody)][:limit],
        }

    def kept_file(self, job_id: str, n: int) -> str:
        """Where the ``n``th document of a piece of work is; "": there is none."""
        with self._connect() as conn:
            row = conn.execute("SELECT path FROM task_files JOIN tasks USING (job) WHERE job = ? AND n = ? AND tasks.state != 'replaced'", (job_id, n)).fetchone()
        return row["path"] if row else ""

    def fresh(self, device: str) -> int:
        """How much work has come to an end since this phone last opened the archive. What he stopped himself is no news to him."""
        with self._connect() as conn:
            return conn.execute("SELECT COUNT(*) FROM tasks WHERE state IN ('done', 'failed') AND ended > COALESCE((SELECT ts FROM looked WHERE device = ?), 0)",
                                (device,)).fetchone()[0]

    def look(self, device: str) -> float:
        """This phone opens the archive now. Returns when it did before; 0: never."""
        with self._connect() as conn:
            row = conn.execute("SELECT ts FROM looked WHERE device = ?", (device,)).fetchone()
            conn.execute("INSERT INTO looked VALUES (?, ?) ON CONFLICT(device) DO UPDATE SET ts = excluded.ts", (device, time.time()))
        return row["ts"] if row else 0.0

    # -- export / forget -------------------------------------------------

    def export(self) -> dict:
        with self._connect() as conn:
            tables = {
                "turns": "SELECT id, ts, session, role, text, source, processed FROM turns ORDER BY id ASC",
                "facts": "SELECT key, value, kind, confidence, evidence, updated_ts FROM facts ORDER BY key ASC",
                "vocab": "SELECT term, count, last_ts FROM vocab ORDER BY count DESC, term ASC",
                "corrections": "SELECT wrong, right, count, updated_ts FROM corrections ORDER BY wrong ASC",
                "style": "SELECT key, value, updated_ts FROM style ORDER BY key ASC",
                "suggestions": "SELECT id, ts, text, reason, status FROM suggestions ORDER BY id ASC",
                "tasks": "SELECT job, ts, ended, order_text, state, result FROM tasks ORDER BY ts ASC",
                "task_files": "SELECT job, n, path FROM task_files ORDER BY job, n",
            }
            return {
                name: [dict(r) for r in conn.execute(sql).fetchall()]
                for name, sql in tables.items()
            }

    def forget(self, key: str) -> bool:
        with self._connect() as conn:
            cur = conn.execute("DELETE FROM facts WHERE key = ?", (key,))
            return cur.rowcount > 0
