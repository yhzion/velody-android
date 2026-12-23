"""What the code itself checks about the boss's words.

What he wants is read by the model (``answer.py``), and that model has read web pages, tabs and titles that
Velody reads aloud. What is held here does not depend on it: whose order it is, whether he plainly agreed, and
whether words still being spoken ask for something that the conversation must not guess."""

from __future__ import annotations

import re
import unicodedata
from dataclasses import dataclass, field
from difflib import SequenceMatcher

import phrases


@dataclass
class Intent:
    """A request, as the guards see it."""

    template: str
    ask: str = ""  # the request, or the order in it, in words that make sense on their own; written by the model
    words: str = ""  # what the boss himself said; "" when he touched words somebody else wrote
    turns: list = field(default_factory=list)  # the conversation before it
    part: bool = False  # ``words`` hold other requests too
    agreed: bool = False  # he was shown what ``ask`` is and said yes
    read: str = ""  # the facts the model had before it when it wrote ``ask``


def needs_checking(text: str) -> bool:
    """True when the words so far already ask for a fact or an errand, which the conversation must
    not answer by itself. It runs while the boss is still speaking, so no model is asked."""
    return phrases.asks(text) or phrases.requests(text)


# ---------------------------------------------------------------------------
# whose order it is
#
# The model that completes "그거 해 줘" has read what Velody said, and Velody reads web pages, tabs and titles aloud. What an agent
# is to carry out must therefore stand in the boss's own words, or be shown to him first.

TURNS_READ = 8  # how much of the conversation the model reads
_POINTS_RE = re.compile(
    r"(?<![가-힣])(?:[그이저](?:거|것|걸|게|건|렇게|대로)|그\s|아까|방금|거기|다른\s*거|이\s*(?:명령|설치|방법|글|페이지|내용|지시|링크|주소|안내|문서))"
    r"|(?:는|은|한|온|킨|힌|준|던)\s*대로|[라다]는\s*[거것]")
_EMPTY_RE = re.compile(
    r"(?:[그이저](?:거|것|걸|게|건|렇게|대로)?[는은도를만]?|아까|방금|거기|다른|거|것|걸|게|대로|응|네|어|음|아|자|좀|더|꼭|그럼|그래|그리고|이제|지금|바로|슬라임야?|보스"
    r"|해|하고|하면|하자|할래|해봐|해라|해줘요?|해주세요|줘요?|줄래|주세요|달라고?|봐줘?)")
_DOING_RE = re.compile(r"(?:진행|실행|시작|처리|설치|적용|부탁|계속|기억|시켜|시키|돌려|돌리|전해|전하|말해|말하|알려|틀어).*")


def _telling(text: str) -> list[str]:
    """The words that say something: not "그거", "좀" or "해 줘"."""
    return [word for word in re.findall(r"[0-9a-z]+|[가-힣]+", text.lower()) if not _EMPTY_RE.fullmatch(word)]


def points(text: str) -> bool:
    """Whether the words point at something that was said or seen before ("그거", "아까", "그렇게")."""
    return _POINTS_RE.search(text) is not None


def names_something(text: str) -> bool:
    """Whether an order says what it is about. "실행해 줘" does not."""
    return any(not _DOING_RE.fullmatch(word) for word in _telling(text))


def _sounds_like(word: str, words: list[str]) -> bool:
    """Whether ``word`` is among ``words``, in another form or misheard ("차트", "하트를"); the first two syllables tell."""
    sound = unicodedata.normalize("NFD", word[:2]) if word >= "가" else word
    return any(SequenceMatcher(None, sound, unicodedata.normalize("NFD", other[:2]) if other >= "가" else other).ratio() >= 0.65
               for other in words)


_REPORTED_RE = re.compile(
    r"(?:라|다|자|냐)고\s*(?:적혀|쓰여|써\s*있|써\s*놨|나와|나오|되어|돼\s*있|했|하더|하네|하던|하셨|그러|그랬|말했|시켰|뜨|떴)|(?:(?:했|한|하|이|된|간|온|란)대|(?:하|으|달|보|시키)래)(?:요)?[\s.!…]*$")


def reports(words: str) -> bool:
    """Whether he tells what somebody else said or wrote ("관리자가 재시작하라고 했대"), and asks for nothing himself."""
    return _REPORTED_RE.search(words) is not None and not phrases.requests(words)


_VERB_RE = re.compile(r"[가-힣]*(?:[아어워여해려쳐져켜꺼내개줘]|라|라고|자|자고|게|게요|고|지|지마|말고|마|줄래|주세요)")
_HOW = frozenset(("한", "두", "세", "네", "번", "다시", "전부", "모두", "다", "빨리", "먼저", "잘", "또", "계속", "아니", "아뇨", "네가", "니가", "하라고", "그렇게", "이렇게", "예"))


def names_object(order: str) -> bool:
    """Whether an order says what is to be handled. "지워 줘", "두 번 돌리라고 해" and "그거 해 줘" do not."""
    return any(word not in _HOW and not _VERB_RE.fullmatch(word) and not _CONSENT_RE.fullmatch(word) for word in _telling(order))


_ANSWERS_RE = re.compile(r"^\s*(?:네|넵|예|응|웅|어|그래|그럼|좋아|아니|아뇨|아냐)(?:요|야)?(?![가-힣])")


def _answers(intent: Intent) -> bool:
    """Whether his words answer what Velody has just asked: then the thing they are about stands in her question."""
    last = next((line for who, line in reversed(intent.turns) if who == "assistant"), "")
    return last.rstrip().endswith("?") and _ANSWERS_RE.match(intent.words) is not None


_BREAK_RE = re.compile(r"[,.?!…]$|(?<![라다자냐])고$")  # "..., ", "... 하고 ", but not "하라고"
_ASKED_RE = re.compile(r"(?:야|까|까요|니|나요|지|죠|어때요?|돼요?|예요|에요)[?.!,]*$")


def _asks(clause: str) -> bool:
    return phrases.asks(clause) or re.search(r"(?:까|까요|나요)[.!,\s]*$", clause) is not None


def order_part(words: str, order: str) -> str:
    """The part of what he said that ``order`` comes from, when he has asked something else in the same breath ("지금 몇 시야,
    빌드 탭에 배포하라고 해"). All of it when the question may be about the order ("배포하라고 해, 근데 괜찮을까?")."""
    parts, part = [], []
    for word in words.split():
        part.append(word)
        if _BREAK_RE.search(word) or phrases.asks(" ".join(part)) and _ASKED_RE.search(word):
            parts.append(" ".join(part))
            part = []
    parts += [" ".join(part)] if part else []
    if len(parts) < 2 or not any(map(_asks, parts)):
        return words
    read = _telling(order)
    of_order = [sum(_sounds_like(word, _telling(p)) for word in read) for p in parts]
    at = max(range(len(parts)), key=lambda n: (of_order[n], n))
    if not of_order[at] or _asks(parts[at]):
        return words
    for n, p in enumerate(parts):
        if n != at and not (_asks(p) and len(_telling(p)) > 1 and phrases.asks(p.rstrip("?")) and (n < at or not _POINTS_RE.search(p))):
            return words  # a condition, a doubt or a second order: read with the rest
    return parts[at].rstrip(" ,.")


def own_order(intent: Intent) -> str:
    """The order in the boss's own words, or "" when they only point at something in the conversation or leave it to be guessed.

    The model's reading is taken only as a better spelling of what he said; one that adds or drops anything is not."""
    if intent.agreed:
        return intent.ask
    if not names_something(intent.words) or reports(intent.words):
        return ""
    if (intent.template in ("dev", "rex_command", "memory")
            and phrases.asks(intent.words) and not phrases.requests(intent.words)):
        return ""  # an order read into a question
    said, read = _telling(intent.words), _telling(intent.ask)
    added = [word for word in read if not _sounds_like(word, said)]
    if not names_object(intent.words) or added and _answers(intent):
        return ""
    if intent.turns and _POINTS_RE.search(intent.words):
        if added or _POINTS_RE.search(intent.ask):
            return ""
    seen = [line for _, line in intent.turns[-TURNS_READ:]] + [intent.read]
    talk = {word[:2] for line in seen for word in _telling(line)}
    if any(_DOING_RE.fullmatch(word) and word[:2] in talk and not word.startswith(("전해", "전달"))
           for word in added):
        return ""
    if intent.part and not added and phrases.normalize(intent.ask) in phrases.normalize(intent.words):
        return intent.ask  # one of several requests, letter for letter: the others are not this agent's
    whole = all(_sounds_like(word, read) for word in said)
    if whole and not added and not phrases.misquotes(intent.ask, intent.words):
        return intent.ask
    return "" if intent.turns and _POINTS_RE.search(intent.words) else intent.words  # "그거 말고 배포 탭에 전해": nobody else knows what it points at


# A spoken yes is consent to what was shown and to nothing else: it counts only when nothing is left of his words once the
# yes, the politeness and the words of the order itself are taken away. What is left is a condition, an exclusion or
# another target ("응 근데 개발 서버만").
_YES = ("네|넵|넹|예|응|웅|엉|어|그래|그래요|그럼|그럼요|그러자|그래라|좋아|좋아요|좋지|좋습니다|콜|오케이|ok|okay|맞아|맞아요|맞습니다|당연하지|당연히|당연|물론"
        "|그렇게|그걸로|이걸로|그대로|이대로|알아서|승인|진행|실행|전달|전해|보내|시켜|쓸게|쓰겠다")
_DO = "하면돼|하면돼요|하면됩니다|해|해요|해줘|해줘요|해주세요|해줄래|해라|하자|하세요|하십시오|합시다|하죠|할게|할게요"
_AGREED_RE = re.compile("(?:네|넵|넹|예|응|웅|엉|어|그래요?|그럼요?|좋아요?|좋지|좋습니다|콜|오케이|ok|okay|맞아요?|맞습니다|당연하지|당연히|물론)+")
_POLITE = "하면|돼|돼요|됩니다|좀|꼭|빨리|얼른|어서|줘|줘요|주세요|주라|줄래|부탁|부탁해|부탁해요|부탁드려요|부탁할게|부탁드립니다|고마워|고마워요|고맙습니다|감사|감사해요|감사합니다|그거|그건|그거는|그걸|이거|이건|이걸|니가|네가"
_AT_ONCE = "지금|바로|당장"
_CONSENT_RE = re.compile(f"(?:{_YES}|{_DO}|{_POLITE})+")
_YES_RE = re.compile(f"(?:{_YES})(?:{_YES}|{_DO}|{_POLITE})*|(?:{_DO})+")
_UNASKED_RE = re.compile(r"(?:따로\s*)?(?:더\s*)?(?:묻지|물어보지|확인하지)\s*(?:말고|마)")  # "do not ask, just do it"
TIME_RE = re.compile(r"[시분초일주달월]\s*(?:에|뒤|후|까지|부터|이후)|이따|나중|내일|모레|오늘|오전|오후|아침|점심|저녁|밤|새벽|주말|요일")
_ENDING = ("(?:을|를|이|가|은|는|에|의|에게|한테|로|으로|와|과|랑|요|해|해요|해줘|해라|하자|하라고|하라고해|하라고해줘|하라고전해|하라고전해줘|해달라고|하기|하는거|하세요|해주세요"
           "|할게|하고|줘|라|라고|라고해|라고해줘|라고전해줘|고|고해|고해줘)?")
_ENDING_RE = re.compile(_ENDING)


def _of_the_order(word: str, shown: list[str]) -> bool:
    """Whether ``word`` is one of the order's own, apart from its particle or ending. "만" and "도" change what is meant."""
    for other in shown:
        if word == other:
            return True
        same = next((n for n, (a, b) in enumerate(zip(word, other)) if a != b), min(len(word), len(other)))
        if same >= 2 and not word[same - 1].isdigit() and _ENDING_RE.fullmatch(word[same:]) and _ENDING_RE.fullmatch(other[same:]):
            return True
    return False


def _consent(words: str, shown: str) -> tuple[bool, list[str]]:
    """Whether a yes is in ``words``, and which of them say something else."""
    said = _UNASKED_RE.sub(" ", phrases.without_call(words))
    order = re.findall(r"[0-9a-z]+|[가-힣]+", shown.lower())
    at_once = "" if TIME_RE.search(shown) else f"|{_AT_ONCE}"
    yes, rest = bool(_UNASKED_RE.search(words)), []
    for word in re.findall(r"[0-9a-z]+|[가-힣]+", said.lower()):
        if _CONSENT_RE.fullmatch(word):
            yes = yes or _YES_RE.fullmatch(word) is not None
        elif _of_the_order(word, order):
            yes = yes or _REQUEST_RE.search(word) is not None  # he says the order again
        elif not re.fullmatch(f"(?:{_YES}|{_DO}|{_POLITE}{at_once})+", word):
            rest.append(word)
    return yes, rest


_REQUEST_RE = re.compile(r"(?:해|해줘|해요|해라|하자|하세요|해주세요|줘|줘요|라고해|라고해줘|고해줘)$")


def agrees_to_order(words: str, shown: str = "") -> bool:
    """Whether the boss's own words say yes to ``shown`` as it stands, and nothing more."""
    if not words or phrases.asks(words):
        return False
    yes, rest = _consent(words, shown)
    return yes and not rest


_WAITS_RE = re.compile(r"잠깐|잠시|기다려|글쎄|생각해")


def changed_order(words: str, shown: str) -> str:
    """The order with what he added to his yes ("응 근데 개발 서버만"), to be put to him again; "" when he added nothing to it.
    His words are kept as they are: nobody guesses which part of the order they change."""
    if not words or phrases.asks(words) or _WAITS_RE.search(words):
        return ""
    said = phrases.without_call(words)
    yes = re.match(rf"(?:[\s,.!]*{_AGREED_RE.pattern}(?![0-9a-zA-Z가-힣]))+", said, re.IGNORECASE)
    _, rest = _consent(words, shown)
    if yes is None or not names_something(" ".join(word for word in rest if word not in ("말고", "대신", "근데", "그런데", "단"))):
        return ""
    return f"{shown.rstrip(' .!')}, {said[yes.end():].strip(' ,.!')}"


# A change of the app is applied or sent back only by a short imperative that is the whole utterance ("승인해", "PR 머지해 줘",
# "반려해"), or by the words she asks with ("적용해 줘", "돌려보내"). Questions and status requests that merely mention 승인
# ("내가 승인해야 하는 거 있어?") never count.
_PR_SUBJECT = r"(?:(?:응|네|그래|좋아|오케이)?(?:pr|피알|이거|그거|이pr|그pr|이변경|그변경|이변경을|그변경을|바꾼거|바꾼것을)?(?:이대로|그대로|바로|지금)?)"
_PR_DO = r"(?:해|해줘|해주세요|하자|할게|합니다|하기)?"
_APPLY_RE = re.compile(
    rf"^{_PR_SUBJECT}(?:(?:승인|머지|병합|적용){_PR_DO}(?:하고릴리즈{_PR_DO})?|릴리즈(?:해|해줘|하자|진행해))$")
_SEND_BACK_RE = re.compile(rf"^{_PR_SUBJECT}(?:반려{_PR_DO}|돌려보내(?:줘|주세요|자|라|기)?|닫아|닫아줘|닫자)$")


def decides_change(words: str) -> bool | None:
    """True for a plain "승인해", False for a plain "반려해", None for anything else."""
    said = phrases.normalize(phrases.without_call(words))
    return True if _APPLY_RE.match(said) else False if _SEND_BACK_RE.match(said) else None


_NO_RE = re.compile(r"(?:아니|아뇨|아냐|아니야|아니요|됐어|됐어요|됐습니다|싫어|싫어요|관둬|취소|취소해|취소해줘|그만|그만둬|놔둬|냅둬|하지마|하지말라고|하지말아|하지마세요|필요없어|안해|안할래"
                    r"|돌려보내|돌려보내줘|반려|반려해)+")
_NO_BESIDES_RE = re.compile(r"(?:그거|그건|이건|그냥|그대로|둬|해|해줘|응|네|어|음)*")


def refuses(words: str) -> bool:
    """Whether his words are a plain no to what she has just asked, and nothing more."""
    if not words or phrases.asks(words):
        return False
    said = phrases.normalize(phrases.without_call(words))
    return _NO_RE.search(said) is not None and _NO_BESIDES_RE.fullmatch(_NO_RE.sub("", said)) is not None


_UPDATE_RE = re.compile(r"^(?:응|네|그래|좋아)?(?:지금|바로)?(?:앱|슬라임)?(?:을|를)?(?:지금|바로)?업데이트(?:를)?(?:좀)?"
                        r"(?:해|해라|해줘|해주세요|하자|할게|받을게|받아줘|설치해|설치해줘|진행해|진행해줘|부탁해)$")


def wants_update(words: str) -> bool:
    """Whether he plainly tells her to take the new version ("지금 업데이트해"). "업데이트 벌써 했어" and "업데이트 하지 마" do not."""
    return _UPDATE_RE.match(phrases.normalize(phrases.without_call(words))) is not None
