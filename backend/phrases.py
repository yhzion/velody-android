"""Spoken Korean on both sides: what the boss's noisy transcripts mean, and how Velody's words are put."""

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

_IN_3D_RE = re.compile(r"(?:3\s?d|[3삼]\s?차원|삼디|쓰리\s?디|입체)\s?(?:모델|모형|변환|만들|(?:적)?으?로(?![딩고봇]))", re.IGNORECASE)
_NOT_3D_RE = re.compile(r"(?:(?!줘|주세요|[가-힣]고\s)[^,.!?])*(?:지\s?(?:마|말)|말고)")  # not another part of the wish: "3D로 보여 주고 글자는 넣지 마" stays one
_TAKES_BACK_RE = re.compile(  # nobody writes a comma for him, so one is not asked for
    r"(?:줘요?|주세요)[\s,.!?]+(?:(?:아니\S*|근데|그냥|그건|이건|그거)[\s,.!?]+)*(?:하지\s?(?:마|말|않)|안\s?할|말고"
    r"|(?:아니\S*|취소\S*|됐\S*|그만\S*|관[두둬]\S*|싫\S*)(?:\s+(?:줘|주세요|할게|할래|하자|해))?[\s,.!?]*$"
    r"|(?:나중에|다음에|이따가?|있다가|내일|모레|주말에|다음\s?(?:주|달|번)에?)(?:[\s,.!?]+\S+){0,2}[\s,.!?]*$)")
_NON_TEXT_RE = re.compile(r"[^0-9a-z가-힣]")
_ADDRESS_LEAD_RE = re.compile(r"^(?:헤이|에이)?벨로디야?")
_ADDRESS_TAIL_RE = re.compile(r"(?:벨로디야?|야)$")
_QUESTION_WORD_RE = re.compile(r"뭐|무엇|무슨|누가|누구|언제|어디|몇|왜|어떻게|어땠|어때")
_NAME = r"(?:벨로디|밸로디|베로디|빌로디|벨로지|벨로리|vell?od[yi]|belody)"  # nothing else sounds like these
_HEARD = r"(?:멜로디|melody)"  # so it is heard two times in five, and it is a word: only the way it is said makes it her name
_HEY = r"(?:헤이|에이|hey|해이|헤에)"
_HERS = r"(?!\s+(?:탭|세션|프로젝트|앱|폴더|서버|저장소|레포|코드|버전|이슈|브랜치|릴리[즈스]))"  # "벨로디 탭에", "벨로디 프로젝트에서": the thing of that name, not a call
_CALL_RE = re.compile(rf"(?:(?<![\uac00-\ud7a3a-z0-9])|(?<=헤이)|(?<=에이)|(?<=안녕)|(?<=안녕하세요)|(?<=야)){_NAME}"
                      rf"|(?<![\uac00-\ud7a3a-z0-9]){_HEY}[\s,]*{_HEARD}|^\s*{_HEARD}(?:야(?![\uac00-\ud7a3])|\s*[,!]|[\s.]*$)", re.IGNORECASE)

_SESSION_INSTRUCTION_MARKERS = ("세션에", "탭에", "세션에게", "탭에게")
_SESSION_SEND_VERBS = ("전해", "보내", "말해", "전달", "지시", "명령")


def in_3d(words: str) -> bool:
    """Whether he wants to see the thing itself in 3D."""
    found = _IN_3D_RE.search(words)
    return found is not None and not _NOT_3D_RE.match(words, found.end()) and not takes_back(words, found.end())


def takes_back(words: str, since: int = 0) -> bool:
    """Whether he takes a wish back or puts it off right after saying it: "…줘, 취소", "…줘 다음 주에 하자"."""
    return _TAKES_BACK_RE.search(words, since) is not None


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
    """True when the utterance calls the assistant by its name, 벨로디."""
    return called(text)


def called(text: str) -> bool:
    """Whether the boss addresses Velody by name.

    The name as recognised stands at the start of a word ("고마워 벨로디", "벨로디야"). "멜로디", which recognition often makes of
    it, counts when a call leads it ("헤이 멜로디") or when he begins with it as one calls somebody ("멜로디야 뭐 해?", "멜로디, 날씨 알려줘")."""
    return _CALL_RE.search(unicodedata.normalize("NFC", text or "")) is not None


_CALL_WORD_RE = re.compile(rf"(?<![\uac00-\ud7a3a-z0-9])(?:{_HEY}[\s,]*(?:{_NAME}|{_HEARD})|{_NAME}{_HERS})야?([,.!?]+)?(?=\s|$)", re.IGNORECASE)


def without_call(text: str) -> str:
    """The words said with a call that does not lead ("좋아 벨로디, 날씨 알려줘" -> "좋아, 날씨 알려줘").

    The name is cut only where it stands as its own word before a pause or the end, so "벨로디에 버튼 추가해 줘"
    keeps its subject. "" when there was no call, or only the call was said."""
    text = text or ""
    if (rest := strip_wake(text)) is not None and not _CALL_WORD_RE.search(text):
        return rest  # "멜로디야 뭐 해?"
    if _CALL_WORD_RE.search(text) is None:
        return text.strip()  # the name is part of the sentence ("벨로디에 버튼 추가해 줘"): the words stay whole
    out = _CALL_WORD_RE.sub(lambda m: m.group(1) or " ", text)
    return " ".join(out.split()).replace(" ,", ",").lstrip(" ,;!?").replace(", ?", "?").rstrip(" ,;")


def asks(text: str) -> bool:
    """True when the utterance asks something: a question mark or a question word."""
    return (text or "").rstrip().endswith("?") or bool(_QUESTION_WORD_RE.search(normalize(text)))


# "알려 줘", "틀어 달라고", "찾아봐": an errand, which the conversation must not pretend to have done.
_REQUEST_RE = re.compile(r"(?:줘요?|주세요|주십시오|줄래요?|주라|달라고?|봐봐?|틀어라?|꺼라?|찾아|멈춰|추천해|시작해)$")


def requests(text: str) -> bool:
    """True when the utterance asks for something to be done."""
    return bool(_REQUEST_RE.search(normalize(text)))


def needs_checking(text: str) -> bool:
    """True when the words so far already ask for a fact or an errand, which the conversation must
    not answer by itself. It runs while the boss is still speaking, so no model is asked."""
    return asks(text) or requests(text)


# "그만" after a whole request takes it back; after half a one it is the end of the sentence ("돌고 있는 테스트 ... 그만").
CANCELS = frozenset(("그만", "그만해", "그만해요", "그만하세요", "그만해줘", "그만둬", "취소", "취소해", "취소해줘", "하지마", "하지마요", "하지마세요"))
_WHOLE_RE = re.compile(r"(?:해|해요|해라|하자|할래|할까|까요?|나요|죠|[어아여]요|니다|세요|시켜|[려켜꺼쳐춰워]|둬|놔|넣어|열어|닫아|읽어|바꿔|있어|없어)$")
_MAYBE_RE = re.compile(r"[라자다대야지나래네어아와봐]$")  # "바다" is a word, and "간다" a sentence
_THING_RE = re.compile(r"(?:노래|카메라|메시지|이미지|페이지|편지|언어|영어|한국어|단어|바다)$")  # ... that he may well want stopped


def complete(text: str) -> bool | None:
    """Whether ``text`` is a request or a sentence by itself, by its last verb. None when that cannot be told."""
    n = normalize(without_call(text))
    if requests(text) or asks(text) or _WHOLE_RE.search(n):
        return True
    return None if _MAYBE_RE.search(n) and not _THING_RE.search(n) else False


_WITHDRAWS_RE = re.compile(r"취소|그만|됐어|관둬|필요없|[가-힣]지마")


def withdraws(text: str) -> bool:
    """Whether ``text`` takes back what he has asked for ("아니 됐어", "틀지 마"), and does not only say more about it."""
    return _WITHDRAWS_RE.search(normalize(text)) is not None


_FILLER_RE = re.compile(r"(?:어+|으+음*|음+|흠+|엄+)[.,!…~]*")


def without_fillers(text: str) -> str:
    """``text`` without the sounds he makes while he thinks ("서버 탭에 어 재시작하라고 해", "... 음")."""
    return " ".join(word for word in text.split() if not _FILLER_RE.fullmatch(word))


_LEANS_RE = re.compile(r"^(?:하라|하자|하고|하는|하래|한다|한대|할지|라고|이라|이란)")


def leans(text: str) -> bool:
    """Whether ``text`` goes on with the word before it ("그만" ... "하라고 전해")."""
    return _LEANS_RE.match(normalize(text)) is not None


_NTH = (("첫번째", "첫째", "1번", "일번"), ("두번째", "둘째", "2번"), ("세번째", "셋째", "3번", "삼번"), ("네번째", "넷째", "4번", "사번"))
_NTH_END = "(?:걸로|거로|것으로|으로|로|거|꺼|것)?(?:해|해줘|할게|할래|하자|갈게|가자|부탁해|틀어|틀어줘|좋아|좋겠어|요)*$"
_NTH_RE = re.compile("^(?:응|네|그럼|나는|난)?(" + "|".join(w for ways in _NTH for w in ways) + ")" + _NTH_END)
_SECOND_RE = re.compile("^(?:응|네|그럼|나는|난)?이번(?=으로|$)" + _NTH_END)  # else "이번 걸로": this one


def nth_choice(text: str, numbered: bool = False) -> int | None:
    """0 for "첫 번째 걸로 해", 1 for "두 번째": the answer to a question with numbered choices. ``numbered``: it answers one
    for certain, so "이 번으로 할게" is number two."""
    said = _strip_address(normalize(text))
    match = _NTH_RE.match(said)
    if match is None:
        return 1 if numbered and _SECOND_RE.match(said) else None
    return next(i for i, ways in enumerate(_NTH) if match[1] in ways)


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
    if re.fullmatch(r"(?:나는|난|저는|전|오늘은|그럼)*이만(?:갈게|잘게|끊을게|들어갈게|가볼게)요?", core):
        return True
    if core == "잘자" or core.endswith("잘자"):
        return True
    if re.search(r"수고했어요?벨로디", core):
        return True
    return False


_WAKE_LEAD_RE = re.compile(
    rf"^\s*(?:(?:(?:야|{_HEY})[\s,]*)+{_NAME}야?|{_NAME}{_HERS}야?|{_HEY}[\s,]*{_HEARD}야?|{_HEARD}(?:야|(?=\s*[,!])|(?=[\s.]*$)))(?=\s|[,!.?]|$)[\s,!.?]*",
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
    if re.search(r"수고했어요?벨로디", n):
        return True
    if _stop_core(n):
        return True
    core = _strip_address(n)
    if core != n and _stop_core(core):
        return True
    return False


# ------------------------------------------------------------- Velody's words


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


def so_far(text: str, share: float) -> str:
    """The whole words in the first ``share`` of ``text``: about what was heard when that much of it had been said."""
    end = round(len(text) * share)
    return text if end >= len(text) else text[:end + 1].rpartition(" ")[0]


# What he may say in half a second, and nothing else. Any other word found in so short a sound is a cough or a door: of 180 of
# those the recognizer made "아멘", "고맙습니다" and the like of 8.
ALONE = frozenset(("네", "넵", "예", "응", "그래", "그래요", "좋아", "좋아요", "맞아", "맞아요", "오케이", "콜", "아니", "아니요", "아니오", "아뇨", "아냐", "아니야", "싫어",
                   "안돼", "됐어", "그만", "그만해", "멈춰", "정지", "꺼", "꺼줘", "취소", "종료", "잠깐", "잠깐만", "다음", "계속", "다시", "왜", "뭐", "뭐야", "승인", "승인해", "벨로디",
                   "벨로디야"))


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


_DIGITS = {**{c: n for n, c in enumerate("0123456789")}, **{c: n for n, c in enumerate("영일이삼사오육칠팔구")}, "공": 0, "륙": 6}
_UNITS = {"십": 10, "백": 100, "천": 1000, "만": 10**4, "억": 10**8}
_COUNTS = (("한", 1), ("하나", 1), ("두", 2), ("둘", 2), ("세", 3), ("셋", 3), ("네", 4), ("넷", 4), ("다섯", 5), ("여섯", 6), ("일곱", 7), ("여덟", 8),
           ("아홉", 9), ("열", 10), ("스물", 20), ("스무", 20), ("서른", 30), ("마흔", 40), ("쉰", 50))
_NUMBER_RE = re.compile(r"\d[\d,]*(?:[십백천만억][\d,십백천만억]*)?|[영공일이삼사오육륙칠팔구십백천만억]+")
_COUNT_RE = re.compile("(열|스물|서른|마흔|쉰)?(" + "|".join(sorted((w for w, _ in _COUNTS), key=len, reverse=True)) + ")")


def _value(digits: str) -> int:
    """"4721", "사칠이일", "2만5천" and "이만 오천" as numbers."""
    total = part = last = 0
    for char in digits:
        if char in _DIGITS:
            last = last * 10 + _DIGITS[char]
        elif (unit := _UNITS.get(char, 0)) >= 10**4:
            total, part, last = total + (part + last or 1) * unit, 0, 0
        elif unit:
            part, last = part + (last or 1) * unit, 0
    return total + part + last


def numbers_in(text: str) -> set[int]:
    """Every reading of the numbers in ``text``: "사칠 이일이야" is 4721 as well as 47 and 47212."""
    found = set()
    for way in (text, re.sub(r"\s+", "", text)):
        for match in _NUMBER_RE.finditer(way):
            run = match[0]
            if run[-1] == "일" and len(run) > 1 and way[:match.start()].rstrip().endswith("월"):
                found.add(_value(run[:-1]))  # "십이월 삼십일" is the thirtieth
                continue
            found |= {_value(run[:end]) for end in range(len(run) - (len(run) > 1 and run[-1] in "이만"), len(run) + 1)}
        counts = dict(_COUNTS)
        found |= {counts.get(m[1], 0) + counts[m[2]] for m in _COUNT_RE.finditer(way)}
    return found


def misquotes(said: str, words: str, pieces: bool = True) -> bool:
    """Whether ``said`` has a number in it that ``words`` do not: "5711" for "사칠이일". Of the numbers written in Hangul only
    long ones, and ``pieces`` of his, are looked at; "이" and "일" are words, too."""
    known = numbers_in(words)
    for run in _NUMBER_RE.findall(re.sub(r"(?<=[만억천])\s+(?=\d)", "", said)):
        read = {_value(run)} | ({_value(run[:-1])} if len(run) > 2 and run[-1] in "이만" else set())
        piece = pieces and len(run) == 2 and any(str(_value(run)) in str(number) for number in known if number > 99)
        if (run[0].isdigit() or len(run) > 2 or piece) and not read & known:
            return True
    return False
