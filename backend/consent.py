"""Whether something may be done that the boss has to want.

What cannot be undone is done by a button only (``button_only``): applying or sending back a change of the app, a new version, and an
order to a tab that is not known to be harmless. No yes in words carries it out (``Actions.by_button``). The one exception is her name
with "승인" (``approves_aloud``), which the boss asked for on 2026-12-26: the gateway takes it for a press of the first button of the
question on the screen.

An order whose every act is harmless leaves on his own words when every part of it is known (``known``): a finished form of telling or
doing, a tab by a name that exists now, harmless acts, and no word besides that is not known either. Otherwise it is put to him, and a
plain yes (``agrees``) or the button carries it out. The check knows what is allowed, not what is dangerous.
Remembering, music and showing are harmless: the mind's reading is enough.

Velody reads web pages, tabs and titles aloud, and the mind that completes "그거 해 줘" has read them. So an order must stand in his
own words, or be shown to him to the letter first; what goes out after his yes is what was shown.

What goes out without a question is therefore never what the mind or a job has written, however much it looks like what he said. It is his
own text: the mind's version only tells which part of it is meant (``weigh``, ``own_words``, ``own_search``), and words for a tab must be
those that can be made of his order (``handed_on``). A comparison that finds two texts alike decides nothing more than that."""

from __future__ import annotations

import re
import unicodedata
from dataclasses import dataclass
from difflib import SequenceMatcher

import phrases

RUN, ASK, REFUSE = "run", "ask", "refuse"


@dataclass(frozen=True)
class Verdict:
    does: str  # RUN; ASK: put it to him; REFUSE: he did not order anything
    order: str = ""  # RUN: what goes out; ASK: what to put to him


# ------------------------------------------------------------ forms of a verb

_WORD_RE = re.compile(r"[0-9a-z]+|[가-힣]+")
_PLAIN = r"0-9A-Za-z가-힣\s.,?!'\"‘’“”()~%:·…+\-"  # what ``_WORD_RE`` can read, and what stands between such words
_PLAIN_RE = re.compile(f"[{_PLAIN}]*")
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
_OF_THE_APP = {"앱", "벨로디", "화면", "글씨", "글자", "글꼴", "크기", "색", "색깔", "버튼", "카드", "노래", "제목", "아이콘", "배경", "다크", "모드", "다크모드", "기능", "설정", "목록", "텍스트", "알림", "메뉴", "가사", "그", "이",
               "위", "아래", "위로", "아래로", "왼쪽", "오른쪽", "가운데", "크게", "작게", "밝게", "어둡게", "파란색", "빨간색", "초록색", "노란색", "검은색", "흰색", "단계"}
_OF_CHARTS = {"차트", "순위", "노래", "음악", "곡", "최신", "최근", "요즘", "인기", "멜론", "지니", "벅스", "빌보드", "유튜브", "한국", "일본", "미국", "국내", "해외", "위부터", "위까지", "일위부터", "십위까지", "탑텐", "조사해서", "찾아서", "알아봐서"}
_PARTICLE_RE = re.compile(r"(?:을|를|이|가|은|는|의|에|에서|에는|에도|으로|로|까지|부터|와|과|랑)$")
_OBJECT_RE = re.compile(r"[가-힣0-9a-z]+(?:을|를|의|에서|까지|부터)$")  # what is looked at may be anything that is one word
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
    stems = {"order": _LOOKS + _RUNS, "build": _BUILDS + _REMOVES}[kind]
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
        elif kind == "build":
            if word not in _OF_THE_APP and bare not in _OF_THE_APP:
                return None
        else:
            follows = next((words[m] for m in sorted(acts) if m > n), "")
            runs = any(follows.startswith(form) for stem in _RUNS for form in (stem, infinitive(stem)))
            if runs and bare not in _RUN_OF | {"단위", "통합", "전체", "하던", "거", "일"}:
                return None
            if not runs and not (word in _ABOUT_WORK or bare in _ABOUT_WORK or len(word) <= 8 and (_OBJECT_RE.fullmatch(word) or _ASKED_OF_RE.fullmatch(word))):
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


_SEARCHES = r"(?:조사|검색|조회(?!\s?수)|알아[보봐내볼]|찾아)"  # how often a film was seen ("조회수") is a thing, and no request
_ASKS_FOR = rf"(?:{_SEARCHES}|알려)"  # to be told is to have it looked up, too
_SEARCH_TAIL_RE = re.compile(rf"(?:(?:^|\s)(?:깊이|자세히|꼼꼼히|한번|한\s번|좀|더))*(?:^|\s){_ASKS_FOR}[가-힣]*(?:\s(?:{_ASKS_FOR}|봐|보고|정리|요약)[가-힣]*)*"
                             r"(?:\s(?:줘|줄래|주세요|달라고))?[\s.!]*$")


def searched(words: str, order: str) -> str:
    """The thing to be looked up, when he has told her to look something up and the order is nothing but that; "" otherwise."""
    tail = _SEARCH_TAIL_RE.search(order)
    if tail is None or not re.search(_ASKS_FOR, words) or re.search(r"지\s?(?:마|말)|말고|필요\s?없", words):
        return ""
    thing = order[:tail.start()].strip(" ,.")
    return thing if thing and only_a_thing(thing) else ""


# A tab that is told something, not one that is only spoken of ("탭 디자인", "탭에서", "탭에 대해").
_TELLS_TAB_RE = re.compile(r"(?:탭|세션)(?:에게|한테|에다|에(?![가-힣])(?!\s*(?:대해|관해)))|(?:라|다|자|냐)고\s*(?:좀\s*)?(?:해|하|전|말해|시켜|부탁)")
_FIRST_RE = re.compile(f"(?![년간분])[{''.join(map(chr, range(0xAC04, 0xD7A4, 28)))}]\\s?(?:뒤|다음|후)에?(?=\\s|$)|(?<![년일달주칠간분])\\s(?:뒤|후)에?(?=\\s|$)|[가-힣]{{2}}후(?=\\s|$)")  # "끈 뒤", "종료 후": something is done first (the syllables end in ㄴ)
_ABOUT_RE = re.compile(r"에\s?(?:대|관)해서?(?=\s|$)")  # "세션 만료에 대해": no "해" that bids anything


def looks_up(words: str, order: str) -> bool:
    """Whether he asks only to find something out and to be told, and the mind wrote no more than that. It changes nothing, so it needs
    no question, and no tab has to do it: the agent in its box reads the tabs, too."""
    for said in (words, order):
        said = said.rstrip(" .!?")
        tail = _SEARCH_TAIL_RE.search(said)
        if tail is None or _TELLS_TAB_RE.search(said) or _FIRST_RE.search(said[:tail.start()]) or not only_a_thing(_ABOUT_RE.sub("", said[:tail.start()]).strip(" ,.")):
            return False
    return True


def only_a_thing(order: str) -> bool:
    """Whether nothing in it could be meant as something to be done. Names may end like verbs do ("루꼴라", "바다")."""
    words = _glued(_WORD_RE.findall(order.lower()))
    return _PLAIN_RE.fullmatch(order) is not None and not _acts(words, _RUNS + _BUILDS + _REMOVES, False) and not any(re.search(r"(?:고|(?<!대해)(?<!관해)(?<!에)서|줘|해|[려켜춰쳐겨져워꺼])$", w) for w in words)


def harmless(kind: str, order: str) -> bool:
    """Whether every part of an order is known and does no harm, whether or not it names a tab. ``kind``: "order" to a tab,
    "chart", "build" (work on the app)."""
    if not _PLAIN_RE.fullmatch(order):
        return False  # nothing below reads other writing, but an agent does
    if kind == "chart":
        return known_chart(order)
    if kind == "build":  # an unknown thing, changed in a known way: "화면에 낚시 게임 넣어 줘"
        words = _glued(_WORD_RE.findall(order.lower()))
        acts = _acts(words, _BUILDS, False)
        if acts and max(acts) == len(words) - 1 and "last" == acts[len(words) - 1] and not any(n not in acts and _VERBAL_RE.search(word) for n, word in enumerate(words)):
            return True
    return known(order, kind, anywhere=True) is not None


def button_only(kind: str, order: str = "") -> bool:
    """Whether only a button does it: a change of the app or a new version, and whatever an agent would do that is not known to be harmless."""
    return kind in ("change", "update") or kind in ("order", "build") and not harmless(kind, order)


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


_HELD_BACK_RE = re.compile(r"(?:지\s?마(?:라|세요|요)?|필요\s?없(?:어요?|는데|겠다)|[줘래]\s*말고|수\s?있(?:어|나|니|어요|나요)|모르겠(?:어요?|네|다)|취소\s?해(?:\s?줘|\s?주세요)?)[\s.,!?]*$")
_LATER_RE = re.compile(r"(?:^|\s)(?:내일|이따가?|나중에|다음에)(?:\s*(?:다시|할게|하자|할래|해|해\s?줘))?요?[\s.,!?]*$")
_NOT_NOW_RE = re.compile(r"\s*(?:나중에|다음에|이따가?)\s+([가-힣]+)")
_PLEASE_RE = re.compile(r"[가-힣]*(?:줘요?|주세요|줄래요?)")
_DO_IT_RE = re.compile(r"[가-힣]*(?:지워|비워|없애|꺼|켜|돌려|보내|열어|닫아|옮겨|바꿔|해|해라|해봐)")


def held_back(words: str) -> bool:
    """Whether he takes a wish back, puts it off or weighs it, in any part of what he says: "하지 마", "취소", "나중에", "근데 괜찮을까", "할 수 있어"."""
    put_off = _NOT_NOW_RE.match(words)
    if put_off and (ord(put_off[1][-1]) - 0xAC00) % 28 != 8:  # "나중에 글씨 키워 줘", not "나중에 볼 글을 모아 줘"
        return True
    return words.rstrip(" .,!?").endswith("말고") or phrases.takes_back(words) or any(
        wonders(part) or _HELD_BACK_RE.search(part) or refuses(part) or _LATER_RE.search(part) for part in [words, *parts(words)])


def several(words: str) -> bool:
    """Whether he orders more than one thing in one breath, with or without a pause: "글씨 키워 줘 다운로드 폴더 지워"."""
    said = [word.strip(".,!?") for word in words.split()]
    return sum(_PLEASE_RE.fullmatch(word) is not None or n == len(said) - 1 and _DO_IT_RE.fullmatch(word) is not None for n, word in enumerate(said)) > 1


_MORE_RE = re.compile(r"[\s,.]+(?:그리고|또)\s")


def _all_of_it(words: str) -> list[str]:
    return [word for word in _glued(_WORD_RE.findall(phrases.without_call(words).lower())) if word not in _POLITE | _AT_ONCE]


def agrees(words: str, part: bool = False) -> bool:
    """Whether all he says is one complete yes. ``part``: his words hold another request, too ("응 그리고 음악 꺼 줘")."""
    if part and (more := _MORE_RE.search(words)):
        words = words[:more.start()]
    if words.rstrip().endswith("?") or words.rstrip(" .!…").endswith(" 좀"):
        return False
    rest = _all_of_it(words)
    if not rest:
        return phrases.normalize(words) in ("알겠어", "알겠습니다")
    while rest and rest[0] in _YES:
        rest.pop(0)
    thus = [word for word in rest if word not in _THUS]
    return thus in ([], ["해"]) or "".join(thus) in _DO


def refuses(words: str) -> bool:
    """Whether all he says is a no."""
    rest = _all_of_it(words)
    return bool(rest) and set(rest) <= _NOS and rest != ["해"]


# Her name has to be in it: "승인" alone is said by people who are there, in films, and by her when she asks.
APPROVAL = "벨로디, 승인"
_APPROVES = {"승인", "승인해", "승인해줘"}


def approves_aloud(words: str) -> bool:
    """Whether all he says is ``APPROVAL``: her name and "승인", and no question."""
    said = unicodedata.normalize("NFC", words)
    return phrases.called(said) and not said.rstrip().endswith("?") and phrases.normalize(phrases.without_call(said)) in _APPROVES


def quotes_approval(text: str) -> bool:
    """Whether ``text``, read aloud, could be heard as ``APPROVAL``."""
    return phrases.normalize(APPROVAL) in phrases.normalize(text)


# He says at the end not to do it. "잊지 마" and its like ask for it all the more.
_NOT_TO = r"(?<!잊)(?<!버리)(?<!까먹)(?<!놓치)(?<!빼먹)(?<!거르)(?<!늦)(?<!까)지\s?(?:마(?:라|세요|요)?|말아(?:라|요|\s?줘|\s?주세요)?|말고)"
_AFTER_ALL = (r"(?:줘요?|주세요|줄래요?)[\s.,!?]+(?:아니\S*\s+)?(?:그냥\s?)?(?:됐어요?|그만(?:해|둬)?|(?:놔|냅)?둬요?|취소(?:해|야|할게)?(?:\s?줘)?|하지\s?(?:마(?:라|세요|요)?|말아\S*))")
_FORBIDS_RE = {deed: re.compile(rf"(?:{ways}|{_AFTER_ALL})[\s.,!?]*$") for deed, ways in {
    "add": rf"{_NOT_TO}|지\s?않아도\s?[돼되]\S*|안\s?(?:해\s?)?(?:줘도|해도)\s?[돼되]\S*|필요\s?없(?:어요?|는데|다)",
    "cancel": r"(?:(?:취소|삭제)(?:는|를)?\s?(?:하|시키)|지우|없애|빼)지\s?(?:마(?:라|세요|요)?|말아\S*|말고)|(?:취소|삭제)\s?(?:안\s?해요?|말고)",
    "move": r"(?:바꾸|옮기|미루|당기|변경하|하)지\s?(?:마(?:라|세요|요)?|말아\S*|말고)",
}.items()}


def forbids(words: str, deed: str) -> bool:
    """Whether he says not to do it: ``deed`` is "add", "cancel" or "move" of a booking. To stop what is booked ("이제 하지 마") is to cancel it."""
    return _FORBIDS_RE[deed].search(words) is not None


# ------------------------------------------------------------ whose order it is

TURNS_READ = 8  # how much of the conversation the mind reads
_POINTS_RE = re.compile(
    r"(?<![가-힣])(?:[그이저](?:거|것|걸|게|건|렇게|대로)|그\s|그때|아까|방금|거기|똑같이|마찬가지로|다른\s*거|이\s*(?:명령|설치|방법|글|페이지|내용|지시|링크|주소|안내|문서))"
    r"|(?:는|은|한|온|킨|힌|준|던)\s*대로|[라다]는\s*[거것]|^\s*(?:끝나면|다\s*되면)")
_EMPTY_RE = re.compile(
    r"(?:[그이저](?:거|것|걸|게|건|렇게|대로)?[는은도를만]?|아까|방금|거기|다른|거|것|걸|게|대로|응|네|어|음|아|자|좀|더|꼭|그럼|그래|그리고|근데|그런데|대신|이제|지금|바로|벨로디야?|보스"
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


def strange(order: str, words: str) -> bool:
    """Whether an order holds writing that he has not said and that no comparison of words sees: another script, signs of a shell,
    what is invisible."""
    return not set(re.sub(f"[{_PLAIN}]", "", order)) <= set(words)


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


def about_tabs(text: str) -> bool:
    """Whether an order is for a tab or a session, where another agent carries it out."""
    return _TAB_RE.search(text) is not None


_NEW_TAB_RE = re.compile(r"(?:.*\s)?(?:새|새로운|새로)\s*(?:탭|세션)(?:을|를|에|에서)?(?:\s*하나)?(?:\s*(?:만들|열)[가-힣]*)?\s")


def _pieces(text: str) -> list[str]:
    """His words as they stand between blanks, each with the marks that hang on it, without those that say nothing. A mark at the end of all says nothing either."""
    return [word for word in _glued(text.lower().strip(_ENDS).split()) if word not in ("좀", "이제")]


_ENDS = " .,!?…~"


def handed_on(order: str, tab: str = "", others: list[str] = ()) -> list[str]:
    """All that may be said to a tab for an order without asking him, the plainest first: what he said, without the name of the tab and
    without "tell it", its last verb as he said it or as an order of its own ("돌리라고" -> "돌려 줘"). ``tab``: "label / title" of the tab
    that is spoken to, ``others`` those of the rest; "" for one that is opened for this order. Empty when nothing is to be said, or not to this tab."""
    if not tab:
        if (new := _NEW_TAB_RE.match(order)) is None:
            return []
        rest = _pieces(order[new.end():])
    elif (span := _names(order, tab, others)) is not None:
        words = _pieces(order)
        ahead = words[:span[0]]
        if ahead and not phrases.without_call(ahead[0]) and (len(ahead) == 1 or ahead[0][-1] in _ENDS):
            ahead = ahead[1:]  # he has called her; in "빌드 탭에 벨로디 폴더 지우라고 해" the name is part of what is to be done
        rest = ahead + words[span[1]:]
    else:
        return []
    while rest and rest[0].strip(_ENDS) in _LEADS:
        rest = rest[1:]
    if len(rest) > 1 and re.search(r"[라자다][고구]$", rest[-2]) and _TELLS_RE.fullmatch(rest[-1]):
        rest = rest[:-1]
    if not rest:
        return []
    *before, last = rest
    last = last.strip(_ENDS)
    ways = [last]
    if last.endswith("달라고"):
        ways = [last[:-3] + "줘", last]
    elif re.search(r"[자다]고$", last):
        ways = [last[:-1], last]
    elif re.search(r"라[고구]$", last) and len(last) > 2 and "말" not in last:
        stem = last[:-2].removesuffix("으") or last[:-2]
        done = infinitive(stem)
        ways = [done + " 줘", last, *sorted(_finished(done))]
    return [" ".join([*before, way]) for way in ways]


def _names(order: str, tab: str, others: list[str]) -> tuple[int, int] | None:
    """Where an order names this tab and no other, in ``_pieces``."""
    words = _pieces(order)
    for at, word in enumerate(words):
        if (found := re.fullmatch(r"([0-9a-z가-힣]*?)(?:탭|세션)(?:에|에게|한테|에다|에다가|에서|을|를|은|는|도|이|가|에는|에도|으로)?", word.strip(_ENDS))) is None:
            continue
        for begin in range(max(at - 4, 0), at + 1):
            name = [part for piece in [*words[begin:at], found[1]] for part in _WORD_RE.findall(piece)]
            if named(name, [tab]) and not named(name, others) and not any(set(name) <= set(_WORD_RE.findall(other.lower())) for other in others):
                return begin, at + 1
    return None


def names_tab(order: str, tab: str, others: list[str]) -> bool:
    """Whether an order names this tab and no other. Each is "label / title"."""
    return _names(order, tab, others) is not None


def same_words(order: str, body: str, tab: str = "", others: list[str] = ()) -> bool:
    """Whether a job wants to say to a tab what the order says, word for word and mark for mark: "1, 2번" is not "12번", and a full stop in the
    middle makes another order of the same words."""
    if not re.fullmatch(r"[0-9A-Za-z가-힣 .,!]+", body):
        return False
    return _pieces(body) in [_pieces(way) for way in handed_on(order, tab, others)]


def closes(order: str) -> bool:
    return re.search(r"닫아|닫고|종료해", order) is not None and re.search(r"말|않|안\s", order) is None


def own_search(words: str, order: str, turns: list = (), hers: bool = True) -> str:
    """What is looked up when he has told her to look something up; "" when the order is no plain search or nothing says what for. It leaves
    without a question: what he says now, and when that does not name it, before it what he has asked to have looked up lately, or
    what he has just heard her say. Without ``hers`` what she has said is not to be looked up (it may stand in his files or his mail), and a bare yes to it
    names nothing. The mind's version tells which of it."""
    if not (thing := searched(words, order)):
        return ""
    own = own_words(words, order) or words
    about = {word[:2] for word in _telling(thing)} - {word[:2] for word in _telling(words)}
    before = [line for who, line in reversed(turns[-TURNS_READ:]) if who == "user" and names_object(line)]
    shares = [len(about & {word[:2] for word in _telling(line)}) if re.search(_SEARCHES, line) else 0 for line in before]
    if max(shares, default=0) > 1:
        line = before[shares.index(max(shares))]
    elif names_object(own):
        return own
    elif not hers:
        return ""
    else:
        # Of hers the end, as far as he has heard it: that is what he answers.
        heard = [" ".join(phrases.sentences(getattr(line, "heard", line))[-2:]) for who, line in turns[-2:] if who != "user"]
        # What was to be done to something is no thing to look up: only a question, what was to be found before, or what speaks of
        # the very thing the mind names (news she has just told).
        line = next((line for line in [*before, *heard] if names_object(line) and "'" not in line
                     and (asks(line) or re.search(_SEARCHES, line) or len(about & {word[:2] for word in _telling(line)}) > 1)), "")
    return f"{line.rstrip(' .,!?')}. {own}" if line else ""


_OF_SEARCHES_RE = re.compile(rf"{_SEARCHES}.*|알려.*|정리.*|요약.*|깊이|자세히|꼼꼼히")


def same_search(one: str, other: str) -> bool:
    """Whether two orders ask to find out the same thing."""
    one, other = ([word for word in _telling(order) if not _OF_SEARCHES_RE.fullmatch(word)] for order in (one, other))
    return bool(one and other) and all(_sounds_like(word, other) for word in one) and all(_sounds_like(word, one) for word in other)


def own_words(words: str, order: str) -> str:
    """What his own agent is told to do: his words as they came, from the first to the last part of them that the mind's order speaks
    of. "" when they do not say what is to be handled ("그거 해 줘")."""
    found, told = parts(words), {word[:2] for word in _telling(order)}
    meant = [n for n, part in enumerate(found) if told & {word[:2] for word in _telling(part)}]
    if not meant:  # misheard, and the mind has spelled it better
        alike = [sum(_sounds_like(word, _telling(part)) for word in _telling(order)) for part in found]
        meant = [alike.index(max(alike))] if any(alike) else []
    clause = " ".join(found[meant[0]:meant[-1] + 1]).rstrip(" ,") if meant else ""
    return _mended(clause, order) if names_object(clause) else ""


def _mended(his: str, order: str) -> str:
    """His words, misheard ones as the mind has spelled them: when it has changed nothing else, that is, each word stands where his does, is as
    long and sounds like it from its beginning to its end ("퇴근 하트" -> "최근 차트")."""
    ours, theirs = his.split(), order.rstrip(" .!").split()
    alike = len(ours) == len(theirs) and all(a == b or len(a) == len(b) and re.fullmatch("[가-힣]+", a + b) and SequenceMatcher(
        None, unicodedata.normalize("NFD", a), unicodedata.normalize("NFD", b)).ratio() >= 0.65 for a, b in zip(ours, theirs))
    return " ".join(theirs) if alike and not phrases.misquotes(order, his) else his


def clause_of(words: str, order: str) -> str:
    """The one of his requests that ``order`` speaks of."""
    return max(parts(words), key=lambda p: sum(_sounds_like(word, _telling(p)) for word in _telling(order)), default=words)


def weigh(words: str, order: str, kind: str, *, turns: list = (), read: str = "", part: bool = False, tabs: list[str] = ()) -> Verdict:
    """What becomes of an order the mind wrote. When his words and the mind's version are both known and say the same, his words run.
    ``turns`` and ``read``: what was said and read before. ``part``: his words hold other requests, too. ``tabs``: those there are now."""
    if strange(order, " ".join([words, *(line for who, line in turns if who == "user")])):
        order = words
    found, clause = parts(words), clause_of(words, order)
    if kind == "memory":
        return _remembered(words, clause, order, turns, read, part)
    asked = wonders(clause) and not _BIDS_RE.search(clause.rstrip(" ,.!"))
    if asked or words and asks(words) and not any(_BIDS_RE.search(p.rstrip(" ,.!")) or phrases.requests(p) for p in found):
        return Verdict(REFUSE)
    mine = order_of = None
    for n, said in [(-1, phrases.without_call(words).rstrip(" ,.!")), *enumerate(p.rstrip(" ,.!") for p in found)]:
        if (his := known(said, kind, tabs)) and (n < 0 or all(_leaves_clear(p) for m, p in enumerate(found) if m != n)):
            mine, clause = his, said
            break
    if mine is not None:
        order_of = known(order, kind, tabs)
        if order_of is not None and _same(mine, order_of) and not phrases.misquotes(order, clause) and not phrases.misquotes(clause, order) and not (turns and points(clause)):
            return Verdict(RUN, clause)
        if order_of is not None and mine.tab == order_of.tab:
            return Verdict(ASK, clause)  # they differ: he is shown his own words
    if kind == "order" and _TAB_RE.search(clause) and says_all(clause) and len(found) == 1 and phrases.misquotes(order, clause):
        return Verdict(ASK, clause)
    return Verdict(ASK, order)


def _same(mine: Known, other: Known) -> bool:
    ours, theirs = mine.says - {"벨로디"}, other.says - {"벨로디"}  # her name may be a call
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
    # It is kept as the mind has mended it, as long as nothing hangs on to a word of his.
    own = not strange(order, words) and all(any(len(word) <= len(other) + 2 for other in said if _sounds_like(word, [other])) for word in _telling(re.sub(r"\d[\d,]*[가-힣]{0,3}", " ", order)))  # the numbers are compared below
    if part:
        return Verdict(RUN, order if own and not phrases.misquotes(order, words) else clause)
    exact = own and not phrases.misquotes(order, words) and all(_sounds_like(word, _telling(order)) for word in _telling(words))
    return Verdict(RUN, order if exact else words)
