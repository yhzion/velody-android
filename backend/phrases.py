"""Spoken Korean on both sides: what the boss's noisy transcripts mean, and how Velody's words are put."""

from __future__ import annotations

import re
import unicodedata

# Applied in order after punctuation/whitespace removal. Multi-character entries
# are replaced before their canonical forms so each variant lands on one shape.
_CONFUSIONS = (
    ("seullaim", "슬라임"),
    ("slime", "슬라임"),
    ("스라임", "슬라임"),
    ("스라인", "슬라임"),
    ("슬라인", "슬라임"),
    ("슬라잉", "슬라임"),
    ("슬라이임", "슬라임"),
    ("슬라임", "슬라임"),
    ("해이", "헤이"),
    ("헤에", "헤이"),
    ("hey", "헤이"),
)

_NON_TEXT_RE = re.compile(r"[^0-9a-z가-힣]")
_ADDRESS_LEAD_RE = re.compile(r"^(?:(?:헤이|에이)슬라임(?:야|아)?|슬라임(?:야|아)?)")
_ADDRESS_TAIL_RE = re.compile(r"(?:슬라임(?:야|아)?|야)$")
_QUESTION_WORD_RE = re.compile(r"뭐|무엇|무슨|누가|누구|언제|어디|몇|왜|어떻게|어땠|어때")
_CALL_RE = re.compile(r"(?:(?<![\uac00-\ud7a3a-z0-9])|(?<=헤이)|(?<=에이)|(?<=안녕)|(?<=안녕하세요)|(?<=야))슬라임")
_CALL_FOLDED_RE = re.compile(r"(?:^|[^\uac00-\ud7a3a-z0-9])(?:(?:헤이|에이|야)\s*)?슬라임")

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
    """True when the utterance calls the assistant by its name, 슬라임."""
    return called(text)


def called(text: str) -> bool:
    """Whether the boss addresses Slime by name.

    The name as recognised stands at the start of a word ("고마워 슬라임", "슬라임아"). A shape that only
    recognition folds onto it ("베이스 라인", "서비스 라인") counts when a call leads it ("헤이 슬라인")."""
    raw = unicodedata.normalize("NFC", text or "").lower()
    if _CALL_RE.search(raw):
        return True
    folded = raw
    for wrong, right in _CONFUSIONS:
        folded = folded.replace(wrong, right)
    return bool(folded.strip()) and bool(_CALL_FOLDED_RE.search(folded)) and "슬라임" not in raw


def without_call(text: str) -> str:
    """The words said with a call that does not lead ("좋아 슬라임, 날씨 알려줘" -> "좋아, 날씨 알려줘").

    The name is cut only where it stands as its own word before a pause or the end, so "슬라임에 버튼 추가해 줘"
    keeps its subject. "" when there was no call, or only the call was said."""
    call = re.compile(r"(?<![\uac00-\ud7a3a-z0-9])(?:(?:헤이|에이|hey|해이|헤에)[\s,]*)?"
                      r"(?:슬라임|스라임|스라인|슬라인|슬라잉|slime)(?:야|아)?([,.!?]+)?(?=\s|$)", re.IGNORECASE)
    text = text or ""
    if call.search(text) is None:
        return text.strip()  # the name is part of the sentence ("슬라임에 버튼 추가해 줘"): the words stay whole
    out = call.sub(lambda m: m.group(1) or " ", text)
    return " ".join(out.split()).replace(" ,", ",").lstrip(" ,;!?").replace(", ?", "?").rstrip(" ,;")


def asks(text: str) -> bool:
    """True when the utterance asks something: a question mark or a question word."""
    return (text or "").rstrip().endswith("?") or bool(_QUESTION_WORD_RE.search(normalize(text)))


# "알려 줘", "틀어 달라고", "찾아봐": an errand, which the conversation must not pretend to have done.
_REQUEST_RE = re.compile(r"(?:줘요?|주세요|주십시오|줄래요?|주라|달라고?|봐봐?|틀어라?|꺼라?|찾아|멈춰|추천해|시작해)$")


def requests(text: str) -> bool:
    """True when the utterance asks for something to be done."""
    return bool(_REQUEST_RE.search(normalize(text)))


_NTH = (("첫번째", "첫째", "1번", "일번"), ("두번째", "둘째", "2번"), ("세번째", "셋째", "3번", "삼번"))  # not "이번": "이번 걸로" is this one
_NTH_RE = re.compile("^(?:응|네|그럼|나는|난)?(" + "|".join(w for ways in _NTH for w in ways) + ")"
                     "(?:걸로|거로|것으로|으로|로|거|꺼|것)?(?:해|해줘|할게|하자|갈게|가자|부탁해|틀어|틀어줘|좋아|좋겠어|요)*$")


def nth_choice(text: str) -> int | None:
    """0 for "첫 번째 걸로 해", 1 for "두 번째": the answer to a question with numbered choices."""
    match = _NTH_RE.match(_strip_address(normalize(text)))
    return next(i for i, ways in enumerate(_NTH) if match[1] in ways) if match else None


# Whisper writes these on silence, music and noise; said alone they are almost never the boss.
_PHANTOMS = frozenset(normalize(t) for t in (
    "Thank you.", "Thank you for watching.", "you", "Okay.", "Whew.", "Bye.", "Bye. Bye.",
    "감사합니다.", "다음 영상에서 만나요!", "Peace.",
))
_SUBTITLE_RE = re.compile(r"자막제공|자막by|구독과좋아요|시청해주셔서감사|유료광고")
_MOAN_RE = re.compile(r"(?!어+$)(?:[아어으음흠흐하허호오우에]+|m+h*m+|h+m+|(?:oh|ooh|ha|ho|uh|ah|wow)+)$")


def is_hallucination(text: str) -> bool:
    """True when the whole transcript is something speech recognition makes of noise: a stock phrase,
    subtitle credits, a moan, one word over and over, or a row of digits."""
    n = normalize(text)
    words = [normalize(w) for w in text.split()]
    return (n in _PHANTOMS or _SUBTITLE_RE.search(n) is not None or _MOAN_RE.match(n) is not None
            or len(words) > 2 and len(set(words)) == 1
            or sum(ch.isdigit() for ch in n) > max(8, len(n) * 0.7))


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
    if re.sub(r"^(?:이제|그럼|자|됐어|오늘은|대화)+", "", core) in {"그만하자", "그만할게", "그만할래"}:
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
    if "수고했어슬라임" in core or re.search(r"수고했어(?:요)?슬라임", core):
        return True
    return False


_WAKE_LEAD_RE = re.compile(
    r"^\s*(?:(?:야|헤이|에이|hey|해이|헤에)\s*)?(?:슬라임|스라임|스라인|슬라인|슬라잉|slime)(?:야|아)?(?=\s|[,!.?]|$)[\s,!.?]*",
    re.IGNORECASE,
)


def strip_wake(text: str) -> str | None:
    """The request spoken together with the wake call ("헤이 슬라임, 날씨 알려줘" -> "날씨 알려줘").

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
    if re.search(r"수고했어(?:요)?슬라임", n):
        return True
    if _stop_core(n):
        return True
    core = _strip_address(n)
    if core != n and _stop_core(core):
        return True
    return False


# ------------------------------------------------------------- Velody's words


def _has_batchim(word: str) -> bool:
    """True when the last spoken syllable ends in a consonant (받침).

    Hangul uses the jamo; digits and Latin letters use their Korean reading."""
    for ch in reversed(word.strip()):
        if "가" <= ch <= "힣":
            return (ord(ch) - 0xAC00) % 28 != 0
        if ch.isdigit():
            return ch in "013678"
        if ch.isalpha():
            return ch.lower() in "lmnr"
        if ch in ")]}\"'」』":
            continue
        return False
    return False


def josa(word: str, with_batchim: str, without: str) -> str:
    """Attach the particle that fits ``word`` (은/는, 이/가, 으로/로, 이에요/예요)."""
    if with_batchim == "으로" and word and "가" <= word[-1] <= "힣" and (ord(word[-1]) - 0xAC00) % 28 == 8:
        return word + without
    return word + (with_batchim if _has_batchim(word) else without)


def hour_ko(hour: int) -> str:
    return f"{'오전' if hour < 12 else '오후'} {hour % 12 or 12}시"


_PARTICLE = r"(?:(?:에서는|에서|으로|까지|부터|이나|은|는|이|가|을|를|의|에|와|과|로|도|만)(?![가-힣]))?"
_UNSPEAKABLE = tuple(re.compile(p) for p in (
    r"https?://\S+",
    r"(?:(?:PR|이슈)\s*)?#\d+(?:\s*[·,/]\s*#\d+)*" + _PARTICLE,
    r"(?:PR|이슈)\s*\d+번" + _PARTICLE,
    r"PR\s*\d+(?=[은는이가을를의에도만과와]?(?![가-힣]))" + _PARTICLE,
    r"(?:[\w.~-]*/)*[\w-]+\.(?:py|kts?|java|md|jsonl?|m?js|tsx?|html|css|sh|toml|ya?ml|gradle|txt|log|apk|cpp|zig|rs|go)(?![A-Za-z0-9_])" + _PARTICLE,
    r"(?<![\w/])(?:~|/[A-Za-z][\w.-]*)(?:/[\w.-]+)*" + _PARTICLE,  # /home/x, /goal
    r"(?<![\w-])--?[a-z][\w-]+" + _PARTICLE,
    r"\b[A-Za-z][A-Za-z0-9]*(?:_[A-Za-z0-9]+)+" + _PARTICLE,  # snake_case
    r"\b[A-Za-z][a-z0-9]+(?:[A-Z][a-z0-9]+){2,}" + _PARTICLE,  # threeHumpsOrMore
    r"\bv\d+(?:\.\d+)+" + _PARTICLE,
    r"\b(?=[0-9a-f]*\d)(?=[0-9a-f]*[a-f])[0-9a-f]{7,40}(?![A-Za-z0-9_])" + _PARTICLE,
))


def spoken(text: str) -> str:
    """``text`` as it may be said aloud: without the numbers, paths and identifiers that mean nothing
    to an ear, and without markup. The last guard; the words themselves are written for speech."""
    text = re.sub(r"[`*]+|^\s*(?:[-•]|#+)\s+", "", text or "", flags=re.M)
    for pattern in _UNSPEAKABLE:
        text = pattern.sub("", text)
    text = re.sub(r"\(\s*[,·/\s]*\)", "", text)
    text = re.sub(r"(?:(?<=^)|(?<=[.!?\s]))[·,/]\s+", " ", " ".join(text.split()))
    return re.sub(r"\s+([.,!?])", r"\1", " ".join(text.split()))


def sentences(text: str) -> list[str]:
    return [s for s in re.split(r"(?<=[.!?])\s+", text.strip()) if s]


BREATH = 45  # characters; takes about two seconds to synthesize and six to say


def breaths(text: str) -> list[str]:
    """``text`` in the pieces it is synthesized in, one while the piece before it is heard: sentences
    and clauses of at most a breath each, the first as short as can be, since the boss waits for it."""
    out: list[str] = []
    for clause in re.split(r"(?<=[.!?,])\s+", text.strip()):
        if out and (len(out[-1]) < 12 or len(out) > 1 and len(out[-1]) + len(clause) < BREATH):
            out[-1] += " " + clause
        else:
            out.append(clause)
    return out


def brief(text: str, limit: int = 160) -> str:
    """The first sentences of ``text`` that fit ``limit`` characters."""
    text = " ".join((text or "").split())
    out = ""
    for sentence in sentences(text):
        if out and len(out) + len(sentence) > limit:
            break
        out += sentence + " "
    return out.strip()


def not_yet_said(text: str, before: str) -> str:
    """``text`` without the sentences of ``before``, the last thing said; "" when nothing new is left.
    A question goes with what it asks about."""
    said = {normalize(s) for s in sentences(before)}
    if all(normalize(s) in said for s in sentences(text)):
        return ""
    return " ".join(s for s in sentences(text) if normalize(s) not in said or s.endswith("?"))


def another(ways: tuple[str, ...], before: str) -> str:
    """One of several ways to say the same, not the one just used."""
    return next(way for way in ways if way != before)
