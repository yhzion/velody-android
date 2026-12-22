"""Wake and stop phrase matching for noisy Korean speech-to-text output."""

from __future__ import annotations

import re
import unicodedata

# Applied in order after punctuation/whitespace removal. Multi-character entries
# are replaced before their canonical forms so each variant lands on one shape.
_CONFUSIONS = (
    ("vellody", "velody"),
    ("vellodi", "velody"),
    ("melody", "velody"),
    ("belody", "velody"),
    ("velodi", "velody"),
    ("velody", "벨로디"),
    ("멜로디", "벨로디"),
    ("밸로디", "벨로디"),
    ("베로디", "벨로디"),
    ("빌로디", "벨로디"),
    ("벨로지", "벨로디"),
    ("벨로리", "벨로디"),
    ("해이", "헤이"),
    ("헤에", "헤이"),
    ("hey", "헤이"),
)

_NON_TEXT_RE = re.compile(r"[^0-9a-z가-힣]")
_ADDRESS_LEAD_RE = re.compile(r"^(?:헤이|에이)벨로디(?:야)?|^벨로디(?:야)?")
_ADDRESS_TAIL_RE = re.compile(r"(?:벨로디|야)$")
_QUESTION_WORD_RE = re.compile(r"뭐|무엇|무슨|누가|누구|언제|어디|몇|왜|어떻게|어땠|어때")

_SESSION_INSTRUCTION_MARKERS = ("세션에", "탭에", "세션에게", "탭에게")
_SESSION_SEND_VERBS = ("전해", "보내", "말해", "전달", "지시", "명령")


def normalize(text: str) -> str:
    """Lowercase, strip punctuation/whitespace, and fold common STT confusions."""
    if not text:
        return ""
    folded = unicodedata.normalize("NFC", text).lower()
    compact = _NON_TEXT_RE.sub("", folded)
    for wrong, right in _CONFUSIONS:
        if wrong in compact:
            compact = compact.replace(wrong, right)
    return compact


def match_wake(text: str) -> bool:
    """True when the utterance calls Velody by a wake phrase."""
    n = normalize(text)
    if not n:
        return False
    if "헤이벨로디" in n or "에이벨로디" in n:
        return True
    if n.startswith("벨로디야"):
        return True
    if "벨로디안녕" in n:
        return True
    return False


def asks(text: str) -> bool:
    """True when the utterance asks something: a question mark or a question word."""
    return (text or "").rstrip().endswith("?") or bool(_QUESTION_WORD_RE.search(normalize(text)))


# Whisper writes these on silence, music and noise; said alone they are almost never the boss.
_PHANTOMS = frozenset(normalize(t) for t in (
    "Thank you.", "Thank you for watching.", "you", "Okay.", "Whew.", "Bye.", "Bye. Bye.",
    "감사합니다.", "시청해 주셔서 감사합니다.", "다음 영상에서 만나요!", "구독과 좋아요 부탁드립니다.",
))


def is_hallucination(text: str) -> bool:
    """True when the whole transcript is one of the phrases speech recognition invents from noise."""
    return normalize(text) in _PHANTOMS


def _is_session_instruction(n: str) -> bool:
    if not any(marker in n for marker in _SESSION_INSTRUCTION_MARKERS):
        return False
    return any(verb in n for verb in _SESSION_SEND_VERBS)


def _strip_address(n: str) -> str:
    stripped = _ADDRESS_LEAD_RE.sub("", n, count=1)
    stripped = _ADDRESS_TAIL_RE.sub("", stripped)
    return stripped


def _stop_core(core: str) -> bool:
    if not core:
        return False
    if core in {"그만하자", "그만할게", "그만할래"}:
        return True
    if "연속대화중지" in core or "연속대화중단" in core or "연속대화꺼" in core:
        return True
    if core == "대화끝" or core.endswith("대화끝") or "대화는여기까지" in core:
        return True
    if "이따다시부를게" in core or "나중에부를게" in core:
        return True
    if "이제됐어고마워" in core:
        return True
    if core == "잘자" or core.endswith("잘자"):
        return True
    if "수고했어벨로디" in core or re.search(r"수고했어(?:요)?벨로디", core):
        return True
    return False


_WAKE_LEAD_RE = re.compile(
    r"^\s*(?:(?:헤이|에이|hey|해이|헤에)\s*)?(?:벨로디|멜로디|밸로디|베로디|velody|melody)(?:야|아)?(?=\s|[,!.?]|$)[\s,!.?]*",
    re.IGNORECASE,
)


def strip_wake(text: str) -> str | None:
    """The request spoken together with the wake call ("헤이 벨로디, 날씨 알려줘" -> "날씨 알려줘").

    Returns "" when the wake call was the whole utterance and None when there was no wake call."""
    rest = _WAKE_LEAD_RE.sub("", text, count=1).lstrip(" ,!.?").rstrip()
    if rest == text.strip():
        return None
    return rest


def match_stop(text: str) -> bool:
    """True when the utterance asks to end continuous conversation."""
    n = normalize(text)
    if not n:
        return False
    if re.search(r"하지마|하지말|마세요|말아줘|하지않", n):
        return False  # "중지하지 마": the boss wants the conversation to continue
    if _is_session_instruction(n):
        return False
    if re.search(r"수고했어(?:요)?벨로디", n):
        return True
    if _stop_core(n):
        return True
    core = _strip_address(n)
    if core != n and _stop_core(core):
        return True
    return False
