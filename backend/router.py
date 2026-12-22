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
    return intent.ask if whole and not added and not phrases.misquotes(intent.ask, intent.words) else intent.words


_ORDER_YES = (
    "맞아", "맞아요", "맞습니다", "그렇게", "그걸로", "그대로", "알아서", "전해", "하면돼", "하면돼요", "쓰겠다", "쓸게", "해줘", "해주세요", "해라", "당연",
    "오케이", "할게", "하자",
)
_ORDER_YES_DO = re.compile(r"(?:전달|실행|진행|승인)(?:해(?!도)|하(?:자|세요|면돼|십시오)|시켜|부탁|$)")  # not "진행 상황 알려 줘"
_ORDER_YES_WORDS = frozenset({"네", "응", "어", "그래", "좋아", "콜"})
_ORDER_NO = (
    "하지마", "하지말", "그만", "됐어", "됐습니다", "아니", "아뇨", "안돼", "안되", "취소",
    "관둬", "하지않", "싫어", "필요없", "그럴필요", "그렇게하지마",
)
_ORDER_NO_HAJI = re.compile(r"(?<![가-힣])하지\s*(?:마|말|않)")  # "확인하지 말고" is not a refusal


def agrees_to_order(words: str) -> bool:
    """Whether the boss's own words plainly answer yes to an order question, not ask one."""
    if not words or phrases.asks(words):
        return False
    normalized = phrases.normalize(words)
    refusal = any(cue in normalized for cue in _ORDER_NO if not cue.startswith("하지")) or _ORDER_NO_HAJI.search(words)
    if refusal:
        return False
    if any(cue in normalized for cue in _ORDER_YES) or _ORDER_YES_DO.search(normalized):
        return True
    tokens = (phrases.normalize(token) for token in re.findall(r"[0-9A-Za-z가-힣]+", words))
    return any(token in _ORDER_YES_WORDS for token in tokens)


# A change of the app is applied or sent back only by a short imperative that is the whole utterance ("승인해", "PR 머지해 줘",
# "반려해"). Questions and status requests that merely mention 승인 ("내가 승인해야 하는 거 있어?") never count.
_PR_SUBJECT = r"(?:(?:응|네|그래|좋아|오케이)?(?:pr|피알|이거|그거|이pr|그pr)?)"
_PR_DO = r"(?:해|해줘|해주세요|하자|할게|합니다)?"
_APPLY_RE = re.compile(
    rf"^{_PR_SUBJECT}(?:(?:승인|머지|병합){_PR_DO}(?:하고릴리즈{_PR_DO})?|릴리즈(?:해|해줘|하자|진행해))$")
_SEND_BACK_RE = re.compile(rf"^{_PR_SUBJECT}(?:반려{_PR_DO}|닫아|닫아줘|닫자)$")


def decides_change(words: str) -> bool | None:
    """True for a plain "승인해", False for a plain "반려해", None for anything else."""
    said = phrases.normalize(phrases.without_call(words))
    return True if _APPLY_RE.match(said) else False if _SEND_BACK_RE.match(said) else None


_UPDATE_RE = re.compile(r"^(?:응|네|그래|좋아)?(?:지금|바로)?(?:앱|슬라임)?(?:을|를)?(?:지금|바로)?업데이트(?:를)?(?:좀)?"
                        r"(?:해|해라|해줘|해주세요|하자|할게|받을게|받아줘|설치해|설치해줘|진행해|진행해줘|부탁해)$")


def wants_update(words: str) -> bool:
    """Whether he plainly tells her to take the new version ("지금 업데이트해"). "업데이트 벌써 했어" and "업데이트 하지 마" do not."""
    return _UPDATE_RE.match(phrases.normalize(phrases.without_call(words))) is not None
