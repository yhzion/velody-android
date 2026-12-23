"""Whether something may be done that the boss has to want: ``weigh`` is the one place that decides it.

Two keys. The mind reads his words as a decision or an order, and the check here agrees; it only blocks or asks again, and never
makes a decision out of words the mind read differently. How much it wants to hear depends on what is at stake (``tier``):

A  cannot be undone: applying or sending back a change of the app, a new version, an order that deletes, overwrites, closes,
   restarts or deploys. A yes by voice counts only as the answer to that question while it is on the screen, with the act named
   and nothing left over. An order that loses data is always put to him first, however clear it was.
B  other orders to a tab, and work on the app: a plain yes to the question on the screen.
An order of his own leaves at once only as an imperative that names its tab and says what is to be done.
C  harmless and easily undone: remembering, looking up, playing. The mind's reading is enough.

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


# ------------------------------------------------------------ what is at stake

# act -> (its stems, what he can say to name it)
ACTS = {
    "apply": ("적용|승인|머지|병합|반영|릴리즈", "적용해"),
    "send back": ("돌려보내|돌려보낼|반려", "돌려보내"),
    "update": ("업데이트|설치|받아|받을", "업데이트해"),
    "delete": ("지우|지워|지울|삭제|비우|비워|없애|날려|밀어|초기화|포맷|리셋|덮어쓰|덮어써|강제로?\\s*푸시|싹\\s*정리", "지워"),
    "close": ("닫|종료|끄|꺼(?!내)|내려(?!받)|중지|죽여", "닫아"),
    "restart": ("재시작|재부팅|리부트", "재시작해"),
    "deploy": (r"배포|릴리즈|출시|머지|병합|푸시(?!\s*알림)", "배포해"),
    "roll back": ("롤백|되돌리|되돌려", "롤백해"),
}
_ABOUT = {"change": "pr 피알 변경 바꾼 것 앱 슬라임", "update": "앱 슬라임 새 버전"}  # what he may call it
_LOSES = {"delete", "roll back"}  # data
_ORDER_ACTS = ("delete", "close", "restart", "deploy", "roll back")
_NEGATED = r"[가-힣]*\s*(?:하지\s*)?(?:마|말|않)"


def acts_in(order: str) -> set[str]:
    """What an order to a tab does that cannot be undone. "로그는 지우지 말라고 해" does nothing of the kind,
    and "배포 탭" is only a name."""
    return {act for act in _ORDER_ACTS if re.search(rf"(?<![가-힣])(?:재|자동|강제|긴급)?(?:{ACTS[act][0]})(?!{_NEGATED}|\s*(?:탭|세션|작업|창))", order)
            and not re.search(rf"(?:{ACTS[act][0]})[가-힣]*지\s*(?:마|말|않)", order)}


def tier(kind: str, order: str = "") -> str:
    """``kind``: "change" or "update" of the app, "order" to a tab, "build" (work on the app), "memory", "research"."""
    if kind in ("change", "update") or kind in ("order", "research") and acts_in(order):
        return "A"
    return "B" if kind in ("order", "build") else "C"


def how_to_say(kind: str, order: str = "") -> str:
    """The words that decide a question of tier A."""
    if kind == "change":
        return "'적용해'나 '돌려보내'"
    return " ".join(f"'{ACTS[act][1]}'" for act in (["update"] if kind == "update" else sorted(acts_in(order))))


# ------------------------------------------------------------- what he said

_WORD_RE = re.compile(r"[0-9a-z]+|[가-힣]+")
_YES = "네|넵|넹|예|응|웅|엉|어|그래요?|그럼요?|그러자|그러세요|좋아요?|좋네요?|좋지|좋습니다|콜|오케이|ok|okay|맞아요?|맞습니다|그렇지|당연하지|당연히|물론"
_DO = ("해|해요|해줘요?|해주세요|해줄래|해라|하자|하세요|하십시오|합시다|하죠|할게요?|해도|하면|해주시면|돼요?|됩니다|괜찮아요?|승인|허락|진행|실행|시작|전달|전해|보내|시켜|부탁|드려요|드립니다"
       "|줘요?|주세요|주라|줄래")
_BESIDES = "그렇게|이렇게|그대로|이대로|그걸로|이걸로|그거|그걸|이거|이걸|알아서|니가|네가|좀|꼭|빨리|얼른|어서|전부|다|모두|이제|음|자|고마워요?|아직|고맙습니다|감사합니다|감사해요|알겠어요?|알겠습니다"
_NO = "아니|아뇨|아냐|아니야|아니요|안|못|말고|말아|말라고|말자|마|마요|마세요|하지|하지마|하지마세요|않아요?|않을래|됐어요?|싫어요?|취소|필요|필요없어요?|없어요?|그만|관둬|놔둬|냅둬|둬"
WORD_CHARS = 14  # "그렇게해주시면됩니다" has ten
_YES_RE = re.compile(f"(?:{_YES})(?:{_YES}|{_DO}|{_BESIDES})*")
_DO_RE = re.compile(f"(?:{_BESIDES})*(?:{_DO})+")
_BESIDES_RE = re.compile(f"(?:{_BESIDES})+")
_NO_RE = re.compile(f"(?:{_NO})(?:{_NO}|{_DO})*")
_ACT_FORM = r"(?:아|어|해|하|으)?(?:줘요?|주세요|주라|줄래|라|라고|자|세요|요|시켜|고|게요?|기|ㄹ게)?(?:할게요?|할래요?|하기|면)?"
_AT_ONCE_RE = re.compile("(?:지금|바로|당장)+")
TIME_RE = re.compile(r"[시분초일주달월]\s*(?:에|뒤|후|까지|부터|이후|있다가)|이따|나중|내일|모레|오늘|오전|오후|아침|점심|저녁|밤|새벽|주말|요일")
_ENDING_RE = re.compile("(?:(?:에)?(?:을|를|이|가|은|는|에|의|에게|한테|로|으로|와|과|랑)|요|해|해요|해줘|해라|하자|하라고|하라고해|하라고해줘|하라고전해|하라고전해줘|해달라고|하기"
                        "|하세요|해주세요|할게|하고|줘|라|라고|라고해|라고해줘|라고전해줘|고|고해|고해줘)?")
_SAID_AGAIN_RE = re.compile(r"(?:해|해줘|하자|줘|라고해|[려워켜춰쳐겨])$")
_ASKS_RE = re.compile(r"(?:까|까요|나요|되나|될지|려나)[.!,\s]*$")
# He tells how things are: "글씨가 너무 작아". What he may want done about it is put to him.
_TELLS_RE = re.compile(r"(?:네|[작많같않좋]아|[없있싫]어|커|[했됐졌났었았렸갔왔]어|보여|거든|더라|[는던]데|나\s*봐|다)(?:요)?[.!\s]*$")
_DATA_RE = re.compile(r"파일|폴더|로그(?!인)|디비|데이터|백업|기록|저장|히스토리")
# He weighs it, or asks whether he may: "해도 돼", "되나", "할까 하는데". Never an order, with or without a question mark.
_WONDERS_RE = re.compile(r"(?:까|까요|나요|[해까]\s*말아|[않하되있없었았했겠좋은던시가오보주렸졌]나|도\s*[돼되]|안\s*[돼되]|면\s*안\s*[돼되]|될지|될는지|려나|은지|을지|ㄹ지|할지)(?:요)?[.!?,\s]*$|[까나]\s*(?:말까|하는데|싶|봐)")
_BIDS_RE = re.compile(r"(?:(?:라|다|자)고\s*(?:좀\s*)?(?:해|전해|말해|시켜|부탁)|줬으면)[가-힣\s]*[.!\s]*$")  # "왜 멈췄는지 알아보라고 해"


def _is(pattern: re.Pattern, word: str) -> bool:
    """Whether the whole word is of this kind. A long one never is: trying every way to cut it would take for ever."""
    return len(word) <= WORD_CHARS and pattern.fullmatch(word) is not None


def asks(words: str) -> bool:
    """Whether he asks something; recognition often leaves the question mark out."""
    return phrases.asks(words) or _ASKS_RE.search(words) is not None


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


@dataclass
class Heard:
    yes: bool = False  # he agrees, in whatever words
    no: bool = False
    acts: frozenset = frozenset()
    rest: tuple = ()  # what is said besides
    named: tuple = ()  # words of the order he repeats
    after_yes: str = ""  # what follows his first yes, as he said it


_DENIES_RE = re.compile(r"(?:적용|승인|머지|병합|반영|업데이트|설치)(?:은|는|을|를)?\s*(?:하지\s*(?:마|말|않)[가-힣]*|안\s*(?:해|할)[가-힣]*)|안\s*받[가-힣]+")


def hear(words: str, kind: str, shown: str) -> Heard:
    """His words, taken apart: what is a yes, a no, the act, a word of the order, and what is left."""
    said = phrases.without_call(words)
    denied = _DENIES_RE.search(said) if kind in ("change", "update") else None
    if denied:
        said = f"{said[:denied.start()]} {said[denied.end():]}"
    order = _WORD_RE.findall(f"{shown} {_ABOUT.get(kind, '')}".lower())
    acts = {"change": ("apply", "send back"), "update": ("update",)}.get(kind) or tuple(acts_in(shown))
    heard, rest, named, found = Heard(no=denied is not None), [], [], set()
    for match in _WORD_RE.finditer(said.lower()):
        word = match[0]
        act = next((act for act in acts if re.fullmatch(f"(?:{ACTS[act][0]}){_ACT_FORM}", word)), None)
        if _is(_NO_RE, word):
            heard.no = True
        elif _is(_YES_RE, word):
            heard.yes = True
            if not (rest or named or heard.no):
                heard.after_yes = said[match.end():].strip(" ,.!")
        elif act is not None:
            found.add(act)
        elif _is(_DO_RE, word):
            heard.yes = True
        elif _is(_BESIDES_RE, word) or _is(_AT_ONCE_RE, word) and not TIME_RE.search(shown):
            continue
        elif mine := _of(word, order):
            named.append(mine)
            heard.yes = heard.yes or _SAID_AGAIN_RE.search(word) is not None  # he says the order again
        else:
            rest.append(word)
    if said.rstrip(" .!…").endswith(" 좀"):
        rest.append("좀")  # "그건 좀"
    if not rest and phrases.misquotes(said, shown):
        rest.append("number")
    heard.acts, heard.rest, heard.named = frozenset(found), tuple(rest), tuple(named)
    return heard


_MORE_RE = re.compile(r"[\s,.]+(?:그리고|또)\s")
_AND_RE = re.compile(r"(?<=[가-힣])(?:과|와|랑|이랑|하고)\s+|\s*,\s*|\s+(?:및|그리고)\s+")


def _part_of(shown: str, named: tuple) -> str:
    """What he has named, when the order is about several things and he repeats only some of them."""
    things = [_WORD_RE.findall(thing.lower()) for thing in _AND_RE.split(shown)]
    if len(things) < 2:
        return ""
    own = [[word for word in thing if not any(_of(word, other) for other in things if other is not thing)] for thing in things]
    hit = [any(word in named for word in words) for words in own]
    if not any(hit) or all(hit):
        return ""
    return re.sub(r"(?:과|와|을|를|랑|이랑|하고)$", "", " ".join(word for word in dict.fromkeys(named) if not _VERB_RE.fullmatch(word)))


def replies(words: str, kind: str, shown: str, order: str) -> bool:
    """Whether an order the mind wrote is his answer to ``shown``, which was put to him: he says yes first, or only repeats it."""
    heard = hear(words, kind, shown)
    if heard.no and not heard.after_yes or asks(words):
        return False
    return bool(heard.after_yes) or (heard.yes or bool(heard.acts)) and not heard.rest and all(_sounds_like(w, _telling(shown)) for w in _telling(order))


# --------------------------------------------------------------- the one check


def weigh(words: str, reading: str, kind: str, shown: str, *, on_screen: bool = False, turns: list = (), read: str = "",
          part: bool = False) -> Verdict:
    """What becomes of an action the mind proposes. ``reading``: how it took his words, "yes" or "no" to what was ``shown``, or
    an "order" it wrote itself (``shown`` is that order). ``on_screen``: he answers the question about this very thing, which was
    on the screen. ``turns`` and ``read``: what was said before. ``part``: his words hold other requests, too."""
    stake = tier(kind, shown)
    if reading == "order":
        mine, order = whose_order(words, shown, turns, read, part, kind)
        if mine == REFUSE:
            return Verdict(REFUSE)
        if not order or kind == "order" and (not says_all(order) or _TAB_RE.search(shown) and not _TAB_RE.search(order)):
            mine, order = ASK, shown
        loses = acts_in(order) & _LOSES and (kind in ("order", "research") or kind == "build" and _DATA_RE.search(order))
        at_once = mine == RUN and not loses and (kind != "order" or _TAB_RE.search(order) is not None)
        return Verdict(RUN if at_once else ASK, order)
    if part and (more := _MORE_RE.search(words)) and hear(words[:more.start()], kind, shown).yes:
        words = words[:more.start()]  # "응 그리고 음악 꺼 줘": the rest is a request of its own
    heard = hear(words, kind, shown)
    if reading == "no":
        if kind == "change":  # it is closed for good
            if heard.acts == {"send back"} and not heard.rest and not asks(words):
                return Verdict(RUN if on_screen else ASK)
            return Verdict(NAME_IT if heard.yes or heard.acts or re.search("반려|돌려보", words) else KEEP)
        agreed = (heard.yes or heard.acts) and not heard.no and not heard.rest
        return Verdict(ASK if agreed and stake != "C" else RUN)  # what is left undone harms nobody
    if stake == "C":
        return Verdict(RUN, shown)
    if not on_screen or asks(words):
        return Verdict(ASK)
    if heard.rest:
        changes = kind not in ("change", "update") and not part and heard.after_yes and not _WAITS_RE.search(words) and names_something(words)
        return Verdict(ASK, f"{shown.rstrip(' .!')}, {heard.after_yes}" if changes else "")
    if heard.no:
        return Verdict(ASK)
    if some := _part_of(shown, heard.named):
        return Verdict(ASK, f"{shown.rstrip(' .!')}, {some}만")
    if stake == "A":
        needed = {"apply"} if kind == "change" else {"update"} if kind == "update" else acts_in(shown)
        return Verdict(RUN, shown) if heard.acts == needed else Verdict(NAME_IT if heard.acts < needed and (heard.yes or heard.acts) else ASK)
    return Verdict(RUN, shown) if heard.yes else Verdict(ASK)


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
_TAB_RE = re.compile(r"탭|세션|창(?:에|을|은|도)")
_HOW = frozenset(("한", "두", "세", "번", "다시", "먼저", "잘", "또", "계속", "원래대로", "놔", "끝나면", "하면", "하던", "마저"))
_WAITS_RE = re.compile(r"잠깐|잠시|기다려|글쎄|생각해")
_REPORTED_RE = re.compile(
    r"(?:라|다|자|냐)고\s*(?:적혀|쓰여|써\s*있|써\s*놨|나와|나오|되어|돼\s*있|했|하더|하네|하던|하셨|그러|그랬|말했|시켰|뜨|떴)|(?:(?:했|한|하|이|된|간|온|란)대|[리우키끄하으달보기추치]래)(?:요)?[\s.!…]*$")
_NOT_HIS_RE = re.compile(r"누가\s*(?:그|시|하|말)|언제\s*(?:그랬|했|시켰)|왜\s*(?:그랬|했|시켰)|뭐라고|시켰|그랬|그런\s*적|한\s*적|말한|써\s*있|적혀|뭐래")
_NEGATION_RE = re.compile(r"지\s*(?:마|말|않)|(?:^|\s)(?:안|못)\s|하지\s*마")


def _telling(text: str) -> list[str]:
    """The words that say something: not "그거", "좀" or "해 줘"."""
    return [word for word in _WORD_RE.findall(text.lower()) if not _EMPTY_RE.fullmatch(word)]


def points(text: str) -> bool:
    """Whether the words point at something that was said or seen before ("그거", "아까", "그렇게")."""
    return _POINTS_RE.search(text) is not None


def names_something(text: str) -> bool:
    return any(not _DOING_RE.fullmatch(word) for word in _telling(text))


def names_object(order: str) -> bool:
    """Whether an order says what is to be handled. "지워 줘", "두 번 돌리라고 해" and "그거 해 줘" do not."""
    return any(word not in _HOW and not any(_is(way, word) for way in (_VERB_RE, _YES_RE, _DO_RE, _BESIDES_RE, _NO_RE)) for word in _telling(order))


def says_all(order: str) -> bool:
    """Whether an order says what is to be done, and with what. "개발 서버에만" and "원래대로 돌려 놔" do not."""
    return names_object(order) and any(_is(_VERB_RE, word) or acts_in(word) for word in _WORD_RE.findall(order))


def _sounds_like(word: str, words: list[str]) -> bool:
    """Whether ``word`` is among ``words``, in another form or misheard ("차트", "하트를"); the first two syllables tell."""
    sound = unicodedata.normalize("NFD", word[:2]) if word >= "가" else word
    return any(SequenceMatcher(None, sound, unicodedata.normalize("NFD", other[:2]) if other >= "가" else other).ratio() >= 0.65
               for other in words)


def tangled(words: str) -> bool:
    """Whether an order may be in the words that is none: a denial, what somebody else said, a question (#94: worth a thought)."""
    return re.search(r"라고|달라|하래", words) is not None and (asks(words) or _NOT_HIS_RE.search(words) is not None or _REPORTED_RE.search(words) is not None)


_JOIN = r"(?:아\s+|그리고\s+)?(?:그리고|또|그\s*다음에?|그러고\s*나서|그리고\s*나서|그런\s*다음에?|참|아\s*맞다|아\s*참|그럼|그러면|근데|그런데)"
_JOIN_RE = re.compile(rf"(?:^|[\s,.?!]+){_JOIN}[\s,]+")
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


def wonders(words: str) -> bool:
    """Whether he asks something, or whether he may do it, with or without a question mark."""
    return asks(words) or _WONDERS_RE.search(words) is not None


def orders(clause: str) -> bool:
    """Whether he tells somebody to do something, and does not only ask or think about it."""
    return not _WONDERS_RE.search(clause) and (not asks(clause) or phrases.requests(clause) or _BIDS_RE.search(clause) is not None)


def _clause(words: str, order: str) -> tuple[str, bool]:
    """The clause ``order`` comes from, when something else is asked beside it ("지금 몇 시야 그리고 빌드 탭에 돌리라고 해"), and
    whether what stands beside it leaves the order clear. A condition, a doubt or a denial does not."""
    found = parts(words)
    if len(found) < 2 or not any(map(asks, found)):
        return words, True
    if _NOT_HIS_RE.search(words):
        return words, False
    read = _telling(order)
    of_order = [sum(_sounds_like(word, _telling(p)) for word in read) for p in found]
    at = max(range(len(found)), key=lambda n: (of_order[n], n))
    if not of_order[at] or not orders(found[at]) or points(found[at]):
        return words, not asks(words) and not any(map(asks, found))
    for n, p in enumerate(found):
        if n != at and not orders(p) and not (len(_telling(p)) > 1 and phrases.asks(p.rstrip("?")) and (n < at or not points(p))):
            return words, False
    return found[at].rstrip(" ,."), True


def whose_order(words: str, order: str, turns: list = (), read: str = "", part: bool = False, kind: str = "order") -> tuple[str, str]:
    """Whether an order the mind wrote is his: (RUN, what goes out), (ASK, "") when it is to be shown to him first, (REFUSE, "")
    when he has given none. ``read``: the facts the mind had before it; a question may be put to the agent that looks things up. The mind's version is taken only as a better spelling of what he said."""
    clause, clear = _clause(words, order)
    if not orders(clause) and kind != "research":
        return (ASK if not _WONDERS_RE.search(clause) and points(clause) and not _NOT_HIS_RE.search(words) and re.search(r"(?:해|줘|주세요)[.!\s]*$", clause) else REFUSE), ""
    if not clear or _REPORTED_RE.search(clause) and not phrases.requests(clause) or _NOT_HIS_RE.search(clause) or re.search(r"[라다]고[.!\s]*$", clause):
        return ASK, ""
    if kind in ("order", "build") and _TELLS_RE.search(clause) and not phrases.requests(clause):
        return ASK, ""
    said, asked_for = _telling(clause), _telling(order)
    added = [word for word in asked_for if not _sounds_like(word, said)]
    asked_before = next((line for who, line in reversed(turns) if who == "assistant"), "").rstrip().endswith("?")
    if not names_object(clause) or added and (part and kind != "memory" or asked_before) or turns and points(clause) and (added or points(order)):
        return ASK, ""
    talk = {word[:2] for line in [*(line for _, line in turns[-TURNS_READ:]), read] for word in _telling(line)}
    if any(_DOING_RE.fullmatch(word) and word[:2] in talk and not word.startswith(("전해", "전달")) for word in added):
        return ASK, ""  # what is to be done with it was read somewhere, and not said by him
    if kind == "memory" and part:  # his words in another order do no harm; another number does, and then his own part is kept
        return RUN, max(parts(words), key=lambda p: sum(_sounds_like(word, _telling(p)) for word in asked_for)) if phrases.misquotes(order, words) else order
    if bool(_NEGATION_RE.search(clause)) != bool(_NEGATION_RE.search(order)) and part:
        return ASK, ""
    if not added and not phrases.misquotes(order, clause) and (part or all(_sounds_like(word, asked_for) for word in said)):
        return RUN, order
    return (ASK, "") if part or turns and points(clause) else (RUN, clause)
