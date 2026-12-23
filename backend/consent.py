"""Whether something may be done that the boss has to want: ``weigh`` is the one place that decides it.

Two keys. The mind reads his words as a decision or an order, and the check here agrees; it only blocks or asks again, and never
makes a decision out of words the mind read differently. The check knows what is allowed, not what is dangerous: whatever it does
not know, an unknown verb, ending or word included, is put to him as a question with buttons.

His own order leaves on his first words only when every part of it is known (``known``): a finished form of telling or doing, a tab
by a name that exists now, acts that are plainly harmless, and no word besides that is not known either.
A question is decided by voice only when all he says, politeness taken off, is a complete form (``reply``): a plain yes for an order
whose acts are harmless; the act itself, finished, for everything else, a change of the app and a new version included.
Remembering and playing are harmless: the mind's reading is enough.

Velody reads web pages, tabs and titles aloud, and the mind that completes "그거 해 줘" has read them. So an order must stand in his
own words, or be shown to him to the letter first; what goes out after his yes is what was shown."""

from __future__ import annotations

import re
import unicodedata
from dataclasses import dataclass
from difflib import SequenceMatcher

import phrases

RUN, ASK, NAME_IT, REFUSE, KEEP = "run", "ask", "name it", "refuse", "keep"


@dataclass(frozen=True)
class Verdict:
    does: str  # RUN; ASK: put (again) what is at stake; NAME_IT: a yes, but he has to press the button or name the act;
    # REFUSE; KEEP: a no that leaves the change waiting
    order: str = ""  # RUN: what goes out; ASK: what to put to him when it is not what was shown before


# ------------------------------------------------------------ forms of a verb

_WORD_RE = re.compile(r"[0-9a-z]+|[가-힣]+")
_VOWELS = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ"


def _syllable(char: str) -> tuple[int, int, int]:
    """Lead, vowel and final consonant of a Hangul syllable."""
    code = ord(char) - 0xAC00
    return code // 588, code % 588 // 28, code % 28


def infinitive(stem: str) -> str:
    """The form a verb is ordered with: 지우 -> 지워, 돌리 -> 돌려, 닫 -> 닫아, 끄 -> 꺼, 재시작하 -> 재시작해."""
    if stem.endswith("하"):
        return stem[:-1] + "해"
    lead, vowel, final = _syllable(stem[-1])
    name = _VOWELS[vowel]
    if final:
        return stem + ("아" if name in "ㅏㅑㅗ" else "어")
    into = {"ㅣ": "ㅕ", "ㅜ": "ㅝ", "ㅗ": "ㅘ", "ㅡ": "ㅏ" if len(stem) > 1 and _VOWELS[_syllable(stem[-2])[1]] in "ㅏㅗ" else "ㅓ"}.get(name, name)
    return stem[:-1] + chr(0xAC00 + lead * 588 + _VOWELS.index(into) * 28)


def _finished(done: str) -> set[str]:
    """The complete ways to order what ``done`` (an infinitive) says: 재시작해 -> 재시작해 줘, 재시작하자, 재시작할게, 재시작 부탁해."""
    forms = {done + end for end in ("", "요", "줘", "줘요", "주세요", "주십시오", "라", "도돼", "도돼요")}
    if done.endswith("해"):
        noun = done[:-1]
        forms |= {noun + end for end in ("하자", "할게", "할게요", "하세요", "하십시오", "합시다", "하면돼", "하면돼요", "하라고해", "하라고해줘", "하라고전해", "하라고전해줘", "부탁해", "부탁해요", "부탁드려요")}
    return forms


# ------------------------------------------------------------- what is known

# What an agent may be told to do without a question: it looks, thinks or tells, and changes nothing.
_LOOKS = ("확인하", "검토하", "리뷰하", "설명하", "요약하", "보고하", "분석하", "조사하", "검색하", "비교하", "점검하", "찾", "찾아보", "보", "살펴보", "알아보", "알리", "알려주", "말해주",
          "세", "세보", "읽", "읽어보", "물어보", "보여주", "기다리", "대기하", "측정하", "계속하", "이어서하", "마저하")
_RUNS = ("돌리", "실행하", "진행하", "시작하", "하")  # harmless with one of these before it, and with nothing else
_RUN_OF = {"테스트", "시험", "빌드", "검사", "린트", "리뷰", "검토", "확인", "점검", "벤치마크", "측정", "계속", "이어서", "마저"}
_BUILDS = ("키우", "줄이", "늘리", "바꾸", "추가하", "넣", "만들", "고치", "수정하", "옮기", "숨기")  # changes of the app: he decides on the result
_REMOVES = ("없애", "빼", "지우")  # of the app, when it is said what
_HOW = {"다시", "한", "두", "세", "네", "번", "더", "전부", "모두", "다", "좀", "빨리", "얼른", "먼저", "지금", "바로", "꼼꼼히", "자세히", "간단히", "잘", "또", "계속", "이어서", "마저", "한번", "이제"}
_ABOUT_WORK = {"테스트", "시험", "빌드", "결과", "상태", "로그", "코드", "에러", "오류", "문제", "문제인지", "원인", "이유", "진행", "상황", "작업", "단위", "통합", "전체", "실패", "목록", "내용", "변경", "사항", "문서", "이슈", "피알",
               "pr", "왜", "뭐", "뭐가", "몇", "개", "어디까지", "언제", "누가", "무슨", "어떤", "얼마나", "어떻게", "하던", "거", "일", "것"}
_OF_THE_APP = {"앱", "슬라임", "화면", "글씨", "글자", "글꼴", "크기", "색", "색깔", "버튼", "카드", "노래", "제목", "아이콘", "배경", "다크", "모드", "다크모드", "기능", "설정", "목록", "텍스트", "알림", "메뉴", "가사", "그", "이",
               "위", "아래", "위로", "아래로", "왼쪽", "오른쪽", "가운데", "크게", "작게", "밝게", "어둡게", "파란색", "빨간색", "초록색", "노란색", "검은색", "흰색", "단계"}
_OF_CHARTS = {"차트", "순위", "노래", "음악", "곡", "최신", "최근", "요즘", "인기", "멜론", "지니", "벅스", "빌보드", "유튜브", "한국", "일본", "미국", "국내", "해외", "위부터", "위까지", "일위부터", "십위까지", "탑텐", "조사해서", "찾아서", "알아봐서"}
_PARTICLE_RE = re.compile(r"(?:을|를|이|가|은|는|의|에|에서|에는|에도|으로|로|까지|부터|와|과|랑)$")
_OBJECT_RE = re.compile(r"[가-힣0-9a-z]+(?:을|를|의|에서|까지|부터)$")  # what is looked at may be anything
_ASKED_OF_RE = re.compile(r"[가-힣]+[는은]지$|[가-힣]*인지$")  # "왜 멈췄는지"
_LEADS = {"응", "네", "예", "그래", "좋아", "자", "저기", "음", "아", "그럼"}
_TELLS_RE = re.compile(r"(?:해|해줘|해주세요|전해|전해줘|전해주세요|말해줘|말해|시켜|시켜줘)요?")
_VERBAL_RE = re.compile(r"(?:고|(?<!대해)(?<!관해)서|면|며|[하리우]자|라|다|줘|해|돼|게|던|든지|려고|려워|[려켜춰쳐겨져워꺼아어여])$")
# He may call a project by its Korean name.
SPOKEN = {"벨로디": "velody", "벨로": "velo", "렉스": "rex"}
_GENERIC = {"작업", "세션", "탭", "창", "개발", "확인", "적용", "정리", "문제", "이동", "진행", "shell"}


def named(name: list[str], tabs: list[str]) -> bool:
    """Whether a tab goes by this name now. ``tabs``: "label / title" of each. A word of a title counts when it is only one tab's."""
    words = [SPOKEN.get(word, word) for word in name]
    if not words:
        return False
    labels = {"".join(_WORD_RE.findall(tab.split(" / ")[0].lower())) for tab in tabs}
    if "".join(name) in labels or "".join(words) in labels:
        return True
    having = [tab for tab in tabs if set(words) <= set(_WORD_RE.findall(tab.lower()))]
    return len(having) == 1 and not set(words) <= _GENERIC


def _acts(words: list[str], stems: tuple[str, ...], tells: bool) -> dict[int, str]:
    """Which of ``words`` order one of ``stems``, and how: "last" for a finished form, "on" for one that goes on ("검토하고")."""
    found = {}
    for n, word in enumerate(words):
        for stem in stems:
            done = infinitive(stem)
            closed = stem if not _syllable(stem[-1])[2] or _syllable(stem[-1])[2] == 8 else stem + "으"
            if word in (stem + "고", done + "서"):
                found[n] = "on"
            elif word in ((closed + "라고", closed + "라구", done + "달라고") if tells else {done, done + "줘", done + "주세요", done + "줘요", done + "요", done + "라"}):
                found[n] = "last"
    return found


def _glued(words: list[str]) -> list[str]:
    """The words with "줘" and its like written to the verb before: "돌려 줘" is one form, and so is "이어서 하라고"."""
    out: list[str] = []
    for word in words:
        if out and word in ("줘", "줘요", "주세요", "주라고", "달라고"):
            out[-1] += word
        else:
            out.append(word)
    return out


@dataclass(frozen=True)
class Known:
    """An order every part of which is known."""

    tab: str
    says: frozenset


def known(clause: str, kind: str, tabs: list[str] = (), anywhere: bool = False) -> Known | None:
    """The order in ``clause`` when all of it is known, else None. ``anywhere``: it need not name a tab, only be harmless."""
    if "?" in clause:
        return None
    words = _glued(_WORD_RE.findall(re.sub(r"((?:라고|라구)(?:\s.*)?\s)(전?)하고\s*$", r"\1\2해", clause.lower())))
    words = [word for word in words if word not in ("에", "을", "를", "의", "에서")]  # recognition writes a particle apart
    while words and words[0] in _LEADS:
        words = words[1:]
    tab = ""
    if kind == "order":
        at = next((n for n, word in enumerate(words) if re.fullmatch(r"[가-힣0-9a-z]*(?:탭|세션)(?:에|에게|한테|에다|에다가|에서|은|도|에는|에도)?", word)), None)
        if at is not None:
            inside = re.sub(r"(?:탭|세션)[가-힣]*$", "", words[at])
            begin = next((n + 1 for n in range(at - 1, -1, -1) if re.search(r"(?:라고|자고)$", words[n])), 0)
            name = [*words[begin:at], *([inside] if inside else [])]
            if not anywhere and not named(name, tabs):
                return None
            tab, words = "".join(name), [*words[:begin], *words[at + 1:]]
        elif not anywhere:
            return None
    tells = len(words) > 1 and re.search(r"(?:라고|라구)$", words[-2]) is not None and _TELLS_RE.fullmatch(words[-1]) is not None
    if tells:
        words = words[:-1]
    stems = {"order": _LOOKS + _RUNS, "research": _LOOKS, "build": _BUILDS + _REMOVES}[kind]
    acts = _acts(words, stems, tells)
    if not words or acts.get(len(words) - 1) != "last":
        return None
    says = set()
    for n, word in enumerate(words):
        if n in acts:
            if kind == "order" and any(word.startswith(form) for stem in _RUNS for form in (stem, infinitive(stem))) and not (n and words[n - 1] in _RUN_OF | _HOW and set(words[:n]) & _RUN_OF):
                return None  # "돌려" says nothing of what is run
            if n < len(words) - 1 and acts[n] == "last":
                return None  # two sentences run together
            says.add(word[:2] if len(word) > 1 else word)
            continue
        bare = _PARTICLE_RE.sub("", word)
        if word.isdigit() or word in _HOW or re.fullmatch(r"\d+", bare):
            pass
        elif kind == "research":
            if _VERBAL_RE.search(word):
                return None
        elif kind == "build":
            if word not in _OF_THE_APP and bare not in _OF_THE_APP:
                return None
        else:
            follows = next((words[m] for m in sorted(acts) if m > n), "")
            runs = any(follows.startswith(form) for stem in _RUNS for form in (stem, infinitive(stem)))
            if runs and bare not in _RUN_OF | {"단위", "통합", "전체", "하던", "거", "일"}:
                return None
            if not runs and not (word in _ABOUT_WORK or bare in _ABOUT_WORK or _OBJECT_RE.fullmatch(word) or _ASKED_OF_RE.fullmatch(word)):
                return None
        if word not in ("좀", "이제", "빨리", "얼른"):
            says.add(bare or word)
    if kind == "build" and all(n in acts or word in _HOW | {"그", "이"} for n, word in enumerate(words)):
        return None  # "지워 줘" names nothing
    return Known(tab, frozenset(says))


def known_chart(words: str) -> bool:
    """Whether all he asks for is a chart: then, and only then, the agent may look it up on his first words."""
    found = _glued(_WORD_RE.findall(re.sub(r"조사한\s*(?:뒤|다음)에|그\s*(?=곡|노래)", "", words.lower())))
    return bool(found) and re.fullmatch(r"(?:틀어|들려)(?:줘|줘요|주세요)?", found[-1]) is not None and "?" not in words and all(
        word.isdigit() or word in _HOW or word in _OF_CHARTS or _PARTICLE_RE.sub("", word) in _OF_CHARTS for word in found[:-1])


def tier(kind: str, order: str = "") -> str:
    """"C" harmless, "B" a plain yes is enough, "A" the act has to be named. ``kind``: "change" or "update" of the app, "order" to
    a tab, "build" (work on the app), "research", "memory"."""
    if kind in ("change", "update"):
        return "A"
    if kind not in ("order", "build", "research"):
        return "C"
    if known(order, kind, anywhere=True) is not None:
        return "B"
    words = _glued(_WORD_RE.findall(order.lower()))
    if kind == "research" and not any(map(_VERBAL_RE.search, words)):
        return "B"  # only the thing to be looked up
    if kind == "build" and (acts := _acts(words, _BUILDS, False)) and max(acts) == len(words) - 1 and not any(n not in acts and _VERBAL_RE.search(word) for n, word in enumerate(words)):
        return "B"  # an unknown thing, changed in a known way
    return "A"


def acts_named(order: str) -> list[tuple[str, tuple[str, ...]]]:
    """The acts of an order that was shown, each as the infinitive he names it with, and the words that must go with it ("삭제 작업"
    of "돌려"). Empty when one of them cannot be told for certain: then only the button decides."""
    words = _glued(_WORD_RE.findall(order.lower()))
    if len(words) > 1 and re.search(r"(?:라고|라구)$", words[-2]) and _TELLS_RE.fullmatch(words[-1]):
        words = words[:-1]
    out = []
    for n, word in enumerate(words):
        last = n == len(words) - 1
        if told := re.fullmatch(r"([가-힣]+)달라고", word):
            done = told[1]
        elif told := re.fullmatch(r"([가-힣]+)(?:라고|라구)", word):
            stem = told[1]
            done = infinitive(stem[:-1] if stem.endswith("으") else stem)
        elif last and (asked := re.fullmatch(r"([가-힣]*[아어여워와해려켜춰쳐겨져꺼내개애세])(?:줘|줘요|주세요|요|라)?", word)):
            done = asked[1]
        elif not last and (on := re.fullmatch(r"([가-힣]+)고", word)):
            done = infinitive(on[1])
        elif not last and (on := re.fullmatch(r"([가-힣]*[아어여워와해려켜춰쳐겨져꺼내개애])서", word)):
            done = on[1]
        elif last or _VERBAL_RE.search(word) or re.search(r"(?:지|말고|음|[은는운한]|다음)$", word) and not _PARTICLE_RE.search(word):
            return []
        else:
            continue
        beside = ()
        if done in {infinitive(stem) for stem in _RUNS} | {"시켜"}:
            since = max((m + 1 for m, w in enumerate(words[:n]) if re.search(r"(?:탭|세션)", w) or _PARTICLE_RE.search(w) or _VERBAL_RE.search(w)), default=0)
            beside = tuple(words[since:n][-2:]) or tuple(w for w in words[max(0, n - 1):n] if not re.search(r"(?:탭|세션)", w) and not _VERBAL_RE.search(w))
            if not beside:
                return []  # "시작해" alone is what he says to anything
        out.append((done, beside))
    return out


def how_to_say(kind: str, order: str = "") -> str:
    """The words that decide a question for which a plain yes is not enough; "" when only its button does."""
    if kind in ("change", "update"):
        return {"change": "'적용해'나 '돌려보내'", "update": "'업데이트해'"}[kind]
    return ", ".join(f"'{' '.join((*beside, done))}'" for done, beside in acts_named(order))


# --------------------------------------------------- his answer to a question

_YES = {"네", "넵", "넹", "예", "응", "웅", "엉", "어", "그래", "그래요", "그럼요", "그러자", "그러세요", "좋아", "좋아요", "좋지", "좋네", "좋네요", "좋습니다", "콜", "오케이", "ok", "okay", "맞아", "맞아요", "맞습니다", "그렇지",
        "당연하지", "당연히", "물론", "네네", "응응", "예예"}
_THUS = {"그렇게", "이렇게", "그대로", "이대로", "그걸로", "이걸로", "그거", "그걸", "이거", "이걸", "알아서", "네가", "니가"}
_POLITE = {"고마워", "고마워요", "고맙습니다", "감사합니다", "감사해요", "좀", "꼭", "빨리", "얼른", "어서", "자", "그럼", "이제", "알겠어", "알겠습니다"}
_AT_ONCE = {"지금", "바로", "당장"}
_DO = {form for stem in ("하", "진행하", "시작하", "실행하", "전하", "전달하", "승인하", "허락하", "시키", "보내") for form in _finished(infinitive(stem))} | {"괜찮아", "괜찮아요", "해주시면됩니다", "하면됩니다", "부탁해", "부탁해요", "부탁드려요",
                                                                                                     "해주시면돼요", "하죠", "해줄래"}
_NOS = {"아니", "아니요", "아니야", "아뇨", "아냐", "됐어", "됐어요", "싫어", "싫어요", "취소", "취소해", "취소해줘", "그만", "그만둬", "관둬", "놔둬", "냅둬", "그냥", "둬", "안", "해", "할래", "하지", "마", "마요", "마세요", "말라고",
        "하지마", "하지마세요", "필요", "없어", "없어요", "필요없어", "아직", "나중에"}
_APPLY = {form for stem in ("적용하", "승인하", "머지하", "병합하", "반영하") for form in _finished(infinitive(stem))}
_SEND_BACK = {form for done in ("돌려보내", "반려해") for form in _finished(done)}
_UPDATE = {form for done in ("업데이트해", "설치해", "받아") for form in _finished(done)} | {"받을게", "받을게요"}
_CHANGE_IS = {"pr", "피알", "변경", "변경을", "바꾼", "것", "것을", "거", "앱", "이", "그", "새", "버전", "버전을", "아니"}
TIME_RE = re.compile(r"[시분초일주달월]\s*(?:에|뒤|후|까지|부터|이후|있다가)|이따|나중|내일|모레|오늘|오전|오후|아침|점심|저녁|밤|새벽|주말|요일")
_ASKS_RE = re.compile(r"(?:까|까요|나요|되나|될지|려나)[.!,\s]*$")
# He weighs it, or asks whether he may: "해도 돼", "되나", "할까 하는데". That is answered, and not put to him as an order.
_WONDERS_RE = re.compile(r"(?:까|까요|나요|[해까]\s*말아|[않하되있없었았했겠좋은던시가오보주렸졌]나|도\s*[돼되]|안\s*[돼되]|면\s*안\s*[돼되]|될지|될는지|려나|은지|을지|ㄹ지|할지)(?:요)?[.!?,\s]*$|[까나]\s*(?:말까|하는데|싶|봐)")


def asks(words: str) -> bool:
    """Whether he asks something; recognition often leaves the question mark out."""
    return phrases.asks(words) or _ASKS_RE.search(words) is not None


def wonders(words: str) -> bool:
    """Whether he asks something, or whether he may do it, with or without a question mark."""
    return asks(words) or _WONDERS_RE.search(words) is not None


YES, NAMED, NO, SENT_BACK, UNKNOWN = "yes", "named", "no", "sent back", ""


def _spoken(words: str, shown: str) -> list[str]:
    said = _glued(_WORD_RE.findall(phrases.without_call(words).lower()))
    return [word for word in said if word not in _POLITE and not (word in _AT_ONCE and not TIME_RE.search(shown))]


def reply(words: str, kind: str, shown: str) -> str:
    """What all of his words together say to the question about ``shown``; UNKNOWN unless they are one complete form."""
    said = _spoken(words, shown)
    if not said:
        return YES if phrases.normalize(words) in ("알겠어", "알겠습니다") else UNKNOWN
    if words.rstrip().endswith("?") or words.rstrip(" .!…").endswith(" 좀") or set(said) <= {"어", "음", "아", "흠"} and len(set(said)) > 1:
        return UNKNOWN  # "어 음" is no yes
    if set(said) <= _NOS and said != ["해"]:
        return NO
    rest = list(said)
    while rest and rest[0] in _YES:
        rest.pop(0)
    if not rest:
        return YES
    of_the_app = kind in ("change", "update")
    last = "".join(word for word in rest if word not in _CHANGE_IS | _THUS) if of_the_app else ""
    if last in (_APPLY if kind == "change" else _UPDATE) and "아니" not in rest:
        return NAMED
    agrees = (thus := [word for word in rest if word not in _THUS]) in ([], ["해"]) or "".join(thus) in _DO
    if of_the_app:
        return YES if agrees else SENT_BACK if kind == "change" and last in _SEND_BACK else UNKNOWN
    if agrees:  # "실행해", "전해 줘": also to an order that is about running something
        return YES
    acts = acts_named(shown)
    if not acts or phrases.misquotes(words, shown):
        return UNKNOWN
    order = _WORD_RE.findall(shown.lower())
    objects = [word for word in order if not any(infinitive_of(word) == done for done, _ in acts)]
    rest = _joined(rest, acts)
    told = [_act_of(word, acts) for word in rest]
    if told[-1] != (acts[-1][0], True):
        return UNKNOWN
    if any(not done and word not in _THUS | _HOW and not _of(word, objects) for word, (done, _) in zip(rest, told)):
        return UNKNOWN
    whole = all(any(done == act for done, _ in told) and all(any(_of(word, [with_it]) for word in rest) for with_it in beside) for act, beside in acts)
    return NAMED if whole else YES


def infinitive_of(word: str) -> str:
    """The infinitive behind a form in an order: 지우고, 지우라고, 지워 줘 -> 지워."""
    if found := re.fullmatch(r"([가-힣]+?)(?:으?라고|으?라구|고)", word):
        return infinitive(found[1])
    return re.sub(r"(?<=[가-힣])(?:서|줘|줘요|주세요|라|요)$", "", word)


def _act_of(word: str, acts: list) -> tuple[str, bool]:
    """Which act of the order ``word`` is a form of, and whether that form is finished; ("", False) when of none."""
    for done, _ in acts:
        telling = re.fullmatch(r"([가-힣]+라[고구])(?:해|해줘|해요|전해|전해줘)", word)
        if word in _finished(done) or telling and infinitive_of(telling[1]) == done:
            return done, True
        if re.search(r"[가-힣](?:고|서)$", word) and infinitive_of(word) == done:
            return done, False
    return "", False


def _joined(words: list[str], acts: list) -> list[str]:
    """Forms that recognition writes in two pieces: "재시작 해 줘", "배포하라고 해"."""
    out: list[str] = []
    for word in words:
        if out and (re.search(r"라[고구]$", out[-1]) and word in ("해", "해줘", "해요", "전해", "전해줘") or _act_of(out[-1] + word, acts)[1] and not _act_of(out[-1], acts)[1]):
            out[-1] += word
        else:
            out.append(word)
    return out


_ENDING_RE = re.compile("(?:(?:에)?(?:을|를|이|가|은|는|에|의|에게|한테|로|으로|와|과|랑)|요|해|해요|해줘|해라|하자|하라고|하라고해|하라고해줘|하라고전해|하라고전해줘|해달라고|하기"
                        "|하세요|해주세요|할게|하고|줘|라|라고|라고해|라고해줘|라고전해줘|고|고해|고해줘)?")
_SAID_AGAIN_RE = re.compile(r"(?:해|해줘|하자|줘|라고해|[려워켜춰쳐겨])$")
def _of(word: str, order: list[str]) -> str:
    """The word of the order that ``word`` is, apart from its particle or ending. "만" and "도" change what is meant."""
    for other in order:
        if word == other:
            return other
        same = next((n for n, (a, b) in enumerate(zip(word, other)) if a != b), min(len(word), len(other)))
        if (same >= 2 or same == min(len(word), len(other))) and _ENDING_RE.fullmatch(word[same:]) and _ENDING_RE.fullmatch(other[same:]):
            return other
        if word[0] == other[0] and _SAID_AGAIN_RE.search(word) and _VERB_RE.fullmatch(other) and _sounds_like(word, [other]):
            return other  # "돌려", of "돌리라고"
    return ""


_MORE_RE = re.compile(r"[\s,.]+(?:그리고|또)\s")
_ADDS_RE = re.compile(r"근데|그런데|대신|말고|먼저|(?:^|\s)단\s|[가-힣](?:만|도)(?:\s|$)|[시분]\s*(?:에|이후|뒤|후)|나중|이따|내일|오늘")
_AND_RE = re.compile(r"(?<=[가-힣])(?:과|와|랑|이랑|하고)\s+|\s*,\s*|\s+(?:및|그리고)\s+")


def _part_of(shown: str, named: tuple) -> str:
    """What he has named, when the order is about several things and he repeats only some of them."""
    things = [_WORD_RE.findall(thing.lower()) for thing in _AND_RE.split(shown)]
    if len(things) < 2:
        return ""
    own = [[word for word in thing if not _VERB_RE.fullmatch(word) and not any(_of(word, other) for other in things if other is not thing)] for thing in things]
    hit = [any(word in named for word in words) for words in own]
    if not any(hit) or all(hit):
        return ""
    return re.sub(r"(?:과|와|을|를|랑|이랑|하고)$", "", " ".join(word for word in dict.fromkeys(named) if not _VERB_RE.fullmatch(word)))


def after_yes(words: str) -> str:
    """What follows his first yes, as he said it ("응 근데 개발 서버만"); "" when he does not begin with one."""
    said = phrases.without_call(words)
    rest = re.sub(rf"^(?:[\s,.!]*(?:{'|'.join(sorted(_YES, key=len, reverse=True))})(?![0-9a-zA-Z가-힣]))+", "", said)
    return "" if rest == said else rest.strip(" ,.!")


def replies(words: str, kind: str, shown: str, order: str) -> bool:
    """Whether an order the mind wrote is his answer to ``shown``, which was put to him: he says yes first, or only repeats it."""
    if asks(words):
        return False
    return bool(after_yes(words)) or reply(words, kind, shown) in (YES, NAMED) and all(_sounds_like(w, _telling(shown)) for w in _telling(order))


# --------------------------------------------------------------- the one check


def weigh(words: str, reading: str, kind: str, shown: str, *, on_screen: bool = False, turns: list = (), read: str = "",
          part: bool = False, tabs: list[str] = ()) -> Verdict:
    """What becomes of an action the mind proposes. ``reading``: how it took his words, "yes" or "no" to what was ``shown``, or
    an "order" it wrote itself (``shown`` is that order). ``on_screen``: he answers the question about this very thing, which was
    on the screen and the last thing she said. ``turns`` and ``read``: what was said before. ``part``: his words hold other
    requests, too. ``tabs``: the tabs there are now."""
    if reading == "order":
        return _ordered(words, shown, kind, turns, read, part, tabs)
    stake = tier(kind, shown)
    if part and (more := _MORE_RE.search(words)) and reply(words[:more.start()], kind, shown) in (YES, NAMED):
        words = words[:more.start()]  # "응 그리고 음악 꺼 줘": the rest is a request of its own
    said = reply(words, kind, shown)
    if reading == "no":
        if kind == "change":  # sent back, it is closed for good
            if said == SENT_BACK:
                return Verdict(RUN if on_screen else ASK)
            return Verdict(NAME_IT if said in (YES, NAMED) or re.search("반려|돌려보", words) or after_yes(words) else KEEP)
        return Verdict(ASK if said in (YES, NAMED) and stake != "C" else RUN)  # what is left undone harms nobody
    if stake == "C":
        return Verdict(RUN, shown)
    if not on_screen or asks(words):
        return Verdict(ASK)
    if said in (YES, NAMED):
        if some := _part_of(shown, tuple(mine for word in _spoken(words, shown) if (mine := _of(word, _WORD_RE.findall(shown.lower()))))):
            return Verdict(ASK, f"{shown.rstrip(' .!')}, {some}만")
        return Verdict(RUN, shown) if said == NAMED or stake == "B" else Verdict(NAME_IT)
    added = after_yes(words)
    changes = kind not in ("change", "update") and not part and _ADDS_RE.search(added) and names_something(added)
    return Verdict(ASK, f"{shown.rstrip(' .!')}, {added}" if changes else "")


# ------------------------------------------------------------ whose order it is

TURNS_READ = 8  # how much of the conversation the mind reads
_POINTS_RE = re.compile(
    r"(?<![가-힣])(?:[그이저](?:거|것|걸|게|건|렇게|대로)|그\s|그때|아까|방금|거기|똑같이|마찬가지로|다른\s*거|이\s*(?:명령|설치|방법|글|페이지|내용|지시|링크|주소|안내|문서))"
    r"|(?:는|은|한|온|킨|힌|준|던)\s*대로|[라다]는\s*[거것]|^\s*(?:끝나면|다\s*되면)")
_EMPTY_RE = re.compile(
    r"(?:[그이저](?:거|것|걸|게|건|렇게|대로)?[는은도를만]?|아까|방금|거기|다른|거|것|걸|게|대로|응|네|어|음|아|자|좀|더|꼭|그럼|그래|그리고|근데|그런데|대신|이제|지금|바로|슬라임야?|보스"
    r"|해|하고|하면|하자|할래|해봐|해라|해줘요?|해주세요|줘요?|줄래|주세요|달라고?|봐줘?)")
_DOING_RE = re.compile(r"(?:진행|실행|시작|처리|설치|적용|부탁|계속|기억|시켜|시키|돌려|돌리|전해|전하|말해|말하|알려|틀어).*")
_VERB_RE = re.compile(r"[가-힣]*(?:[아어워여해려쳐져켜꺼내개줘봐]|라|라고|자|자고|게|게요|고|지|지마|말고|마|줄래|주세요)")
_SCRAP = {"한", "두", "세", "번", "다시", "먼저", "잘", "또", "계속", "원래대로", "놔", "끝나면", "하면", "하던", "마저"}
_TAB_RE = re.compile(r"탭|세션")


def _telling(text: str) -> list[str]:
    """The different words that say something: not "그거", "좀" or "해 줘"."""
    return [word for word in dict.fromkeys(_WORD_RE.findall(text.lower())) if not _EMPTY_RE.fullmatch(word)]


def points(text: str) -> bool:
    """Whether the words point at something that was said or seen before ("그거", "아까", "그렇게")."""
    return _POINTS_RE.search(text) is not None


def names_something(text: str) -> bool:
    return any(not _DOING_RE.fullmatch(word) for word in _telling(text))


def names_object(order: str) -> bool:
    """Whether an order says what is to be handled. "지워 줘", "두 번 돌리라고 해" and "그거 해 줘" do not."""
    return any(word not in _SCRAP | _HOW | _YES | _THUS | _POLITE | _NOS | _DO and not _VERB_RE.fullmatch(word) for word in _telling(order))


def names_all(sentence: str, thing: str) -> bool:
    """Whether a sentence names everything that ``thing`` names."""
    return bool(told := _telling(thing)) and all(_sounds_like(word, _telling(sentence)) for word in told)


def says_all(order: str) -> bool:
    """Whether an order says what is to be done, and with what. "개발 서버에만" and "원래대로 돌려 놔" do not."""
    return names_object(order) and any(_VERB_RE.fullmatch(word) for word in _WORD_RE.findall(order))


def _sounds_like(word: str, words: list[str]) -> bool:
    """Whether ``word`` is among ``words``, in another form or misheard ("차트", "하트를"); the first two syllables tell."""
    sound = unicodedata.normalize("NFD", word[:2]) if word >= "가" else word
    return any(SequenceMatcher(None, sound, unicodedata.normalize("NFD", other[:2]) if other >= "가" else other).ratio() >= 0.65
               for other in words)


_JOIN = r"(?:아\s+|그리고\s+)?(?:그리고|또|그\s*다음에?|그러고\s*나서|그리고\s*나서|그런\s*다음에?|참|아\s*맞다|아\s*참|그럼|그러면|근데|그런데)"
_JOIN_RE = re.compile(rf"(?:^|[\s,.?!]+){_JOIN}[\s,]+")
_BIDS_RE = re.compile(r"(?!.*말아)(?:(?:라|다|자)고\s*(?:좀\s*)?(?:해|전해|말해|시켜|부탁)|줬으면)[가-힣\s]*[.!\s]*$")  # "왜 멈췄는지 알아보라고 해"
_BREAK_RE = re.compile(r"[,.?!…]$|(?<![라다자냐])고$|(?:면서|한\s*다음에|한\s*뒤에)$")  # "..., ", "... 하고 ", but not "하라고"
_ASKED_RE = re.compile(r"(?:야|까|까요|니|나요|(?<![는은을할한인까])지|죠|어때요?|돼요?|예요|에요)[?.!,]*$")


def parts(words: str) -> list[str]:
    """What he said, cut where one request may end and another begin."""
    out = []
    for piece in _JOIN_RE.split(phrases.without_call(words)):
        part = []
        for word in piece.split():
            part.append(word)
            if _BREAK_RE.search(word) or phrases.asks(" ".join(part)) and _ASKED_RE.search(word):
                out.append(" ".join(part))
                part = []
        out += [" ".join(part)] if part else []
    return [part for part in out if _telling(part)]


def requests_in(words: str) -> int:
    """How many requests may be in his words, at most; one for small talk that only has several clauses."""
    found = parts(words)
    return len(found) if any(phrases.needs_checking(part.rstrip(" ,.!")) or asks(part) or _BIDS_RE.search(part) for part in found) else min(1, len(found))


# What may stand beside an order and leave it clear: another request that is complete.
_BESIDE_RE = re.compile(r"(?:(?:음악|노래|소리|화면|날씨|시간|불)[가-힣]*\s*(?:좀\s*|다\s*)?(?:끄|꺼\s*주|틀|틀어\s*주|치우|치워\s*주|알려\s*주|비우)고|(?:그거\s*|이거\s*)?(?:기억하고|기억해\s*주고))$"
                        r"|(?:음악|노래|소리|화면|날씨|시간)[가-힣]*\s*(?:좀\s*)?(?:꺼|틀어|치워|알려|비워)(?:\s*(?:줘|주세요))?$|(?:그거\s*|이거\s*)?기억해(?:\s*줘)?$")


_ASIDE_RE = re.compile(r"(?:지금|오늘|내일|서울|바깥|밖에?|\s)*(?:몇\s*시|며칠|무슨\s*요일|날씨|기온|비\s*[와오])(?:는|가)?\s*(?:어때|어떠니|야|지|니|예요|이야|이지|나)?(?:요)?\??")


def _leaves_clear(beside: str) -> bool:
    """Whether what stands beside an order is a known request of its own; anything else may be a condition, a doubt or somebody else."""
    said = beside.strip(" ,.!")
    return _ASIDE_RE.fullmatch(said) is not None or _BESIDE_RE.fullmatch(said) is not None


def _ordered(words: str, order: str, kind: str, turns: list, read: str, part: bool, tabs: list[str]) -> Verdict:
    """What becomes of an order the mind wrote. It runs when his words and the mind's version are both known, and say the same."""
    found = parts(words)
    clause = max(found, key=lambda p: sum(_sounds_like(word, _telling(p)) for word in _telling(order)), default=words)
    if kind == "memory":
        return _remembered(words, clause, order, turns, read, part)
    asked = kind != "research" and wonders(clause) and not _BIDS_RE.search(clause.rstrip(" ,.!"))
    if asked or kind != "research" and words and asks(words) and not any(_BIDS_RE.search(p.rstrip(" ,.!")) or phrases.requests(p) for p in found):
        return Verdict(REFUSE)
    mine = order_of = None
    for n, said in [(-1, phrases.without_call(words).rstrip(" ,.!")), *enumerate(p.rstrip(" ,.!") for p in found)]:
        if (his := known(said, kind, tabs)) and (n < 0 or all(_leaves_clear(p) for m, p in enumerate(found) if m != n)):
            mine, clause = his, said
            break
    if mine is not None:
        order_of = known(order, kind, tabs)
        if order_of is None and kind == "research" and tier(kind, order) == "B":
            order_of = Known("", mine.says)  # the mind wrote down only the thing to be looked up
            if any(not _sounds_like(word, _telling(clause)) for word in _telling(order)):
                order_of = None
        if order_of is not None and _same(mine, order_of) and not phrases.misquotes(order, clause) and not phrases.misquotes(clause, order) and not (turns and points(clause)):
            return Verdict(RUN, order)
        if order_of is not None and mine.tab == order_of.tab:
            return Verdict(ASK, clause)  # they differ: he is shown his own words
    if kind == "order" and _TAB_RE.search(clause) and says_all(clause) and len(found) == 1 and phrases.misquotes(order, clause):
        return Verdict(ASK, clause)
    return Verdict(ASK, order)


def _same(mine: Known, other: Known) -> bool:
    ours, theirs = mine.says - {"슬라임"}, other.says - {"슬라임"}  # her name may be a call
    return SPOKEN.get(mine.tab, mine.tab) == SPOKEN.get(other.tab, other.tab) and all(
        all(_sounds_like(word, list(b)) for word in a) for a, b in ((ours, theirs), (theirs, ours)))


def _remembered(words: str, clause: str, order: str, turns: list, read: str, part: bool) -> Verdict:
    """What he wants kept does no harm. What he only points at may have come from a page: it is shown to him first."""
    if asks(clause) and not phrases.requests(clause):
        return Verdict(ASK if points(clause) else REFUSE, order)
    said = _telling(clause)
    added = [word for word in _telling(order) if not _sounds_like(word, said)]
    asked_before = next((line for who, line in reversed(turns) if who == "assistant"), "").rstrip().endswith("?")
    talk = {word[:2] for line in [*(line for _, line in turns[-TURNS_READ:]), read] for word in _telling(line)}
    if (not names_object(clause) or added and asked_before or turns and points(clause) and (added or points(order))
            or any(_DOING_RE.fullmatch(word) and word[:2] in talk for word in added)):
        return Verdict(ASK, order)
    if part:
        return Verdict(RUN, clause if phrases.misquotes(order, words) else order)
    exact = not added and not phrases.misquotes(order, words) and all(_sounds_like(word, _telling(order)) for word in _telling(words))
    return Verdict(RUN, order if exact else words)
