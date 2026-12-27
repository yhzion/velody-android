"""Who the boss is talking to while the conversation is open.

The microphone of an open conversation hears everything: what he says to Velody, what he says to somebody beside him, and
what they answer. Haru hears it too and answers all of it, so what she says reaches the phone only when the words are for
her. That has to be known before she begins to speak, about 1.2 s after his last word, and the model that finds out what he
wants (the router: ``answer.py``) needs 0.5 to 3 s. So three things are asked, the quickest first:

    evidence   at once    her name, the orb just pressed, an answer to her question, an order, a follow-up to her answer
    the ear    0.3 s      a small model that is asked one thing only: is this said to Velody?
    the router 0.5-3 s    what he wants; "none" is side talk

Any of them lets her speak. A follow-up is the weakest: people also turn to each other right after her answer, so when the ear
takes such words for somebody else's, she falls silent and they wait for the router like any others. Once the router has read
side talk a follow-up no longer counts: she listens and says nothing until something else brings her back. What is side talk is
taken out of the conversation again: no caption, nothing in the memory, nothing for later requests to read.

When it is not clear, his request wins: an ear that does not answer changes nothing, and what the router wants done is done. That is seldom: when the chosen
model turns the ear away the next one is asked at once (``model_choice.answer``; of 104 sentences on 2026-12-24 Sonnet had 100 right in 0.8 s, Opus with room to
think 99 in 0.9 s, dmvm-flash 98 in 1.8 s). The router begins beside
a slow one after ``EAR_S``, and what Haru says to words that only follow her answer is held back until the ear has told (``undecided``), then played whole.
Small talk asks for nothing, and what people say to each other reads like it ("양말은 어디 뒀어?"): bunker-flash takes 22 of 52 such
sentences for small talk with Velody. So it is hers only when something else tells so too, and so are words the
ear has refused that ask for nothing by their form and name nothing that was just talked about ("이번 겨울은 눈이 두 번 왔대" is looked up by the router). A question about the world is not held to that:
on 2026-12-23 the ear took "루꼴라 가격이 왜 이렇게 올랐어" for talk about the kitchen, and he had to ask again. A song is: the router hears the name of one in
anything, and on 2026-12-24 "키모트 들어가죠" played one in a cinema. When the ear says no, or nothing while they talk among themselves, he has to have asked for it.

A tap is for one request. Its first sentence is his without a doubt; what follows needs evidence as in a conversation, and there the ear decides before the
router is asked: on 2026-12-24 one tap in the car went on for more than two minutes, because whatever his family said counted as his. Nor does their talk keep
the tap open (``holds``) or cut her short (``told_at``).

A hold is no such tap: the phone is muted, and he is heard only while his finger is on the screen. All he says then is his without a doubt, however many
sentences it is (``held``). When he mutes an open conversation nothing changes here: what he has said in it is judged as in any conversation.

An answer to words that were not his is a nuisance; a job of the agent or a question that asks his leave for something is worse. On that evening a scrap
that the ear had refused became a job of 17 minutes that asked him three times to allow a command. What works for him needs more than the router's word (``vouches``).

Near the end of some songs Velody holds the microphone out to him and wants him to sing (stage/sing_along.py). The stage says when that is and what is sung, the
phone where the song is. What he sings or shouts then is no request and goes nowhere (``sings``); an order in that moment is one as ever.
"""

from __future__ import annotations

import asyncio
import logging
import math
import re
import unicodedata
from collections import deque
from dataclasses import dataclass
from difflib import SequenceMatcher
from typing import Any, Callable

import handover
import model_choice
import phrases

log = logging.getLogger("velody.side_talk")

FOLLOW_S = 8.0  # words that begin this soon after her voice, or after his own words to her, go on with that talk
ANSWER_S = 30.0  # the first words this soon after a question of hers answer it; one that is up in ``ask`` waits as long as it is
PRESS_S = 10.0  # the first words after the orb are for her
OPENED_S = 60.0  # ... and most likely still when he takes his time, unless the router says otherwise
EAR_S = 0.6  # the ear answers in 0.27 s (90 %: 0.33 s); later than this the router does not wait for it
EAR_ASIDE_S = 2.0  # ... but while they talk among themselves it does; and no answer that takes longer is of any use
WAIT_FRAMES = 38  # five seconds of Haru's voice wait for the router
OPENS_S = 0.3  # the voice detector tells so long after its first sound that somebody speaks
UNKNOWN_S = 4.0  # the look-ahead has found words by then, and the ear has judged them: a sound without words is no request
MERGING_S = 2.0  # words not handed over so long after they were recognised never will be: a phantom, her own echo

FOLLOWS = "follows after"
THE_ROUTER, NO_TALK, A_YES = "the router", "no side talk lately", "a yes or a no"
THE_EAR = "the ear"
WORKS = ("agent", "job", "allow", "dev", "song", "archive", "later")  # what the router may not take for his by itself
LOOKED_UP = ("research", "recall", "explain", "unable")  # ... and these only when they ask for something by their form
WISH_RE = re.compile(r"(?:번역|글자|글씨|자막|가사|배경|그림|화면|색).*(?:좋겠|싶|빼|없애|바꿔|바꾸|줄여|키워|크게|작게|밝|어둡|어두|안보|안나|보여(?:줘|달|줄)|너무(?:커|크|작|많|진|흐)|커졌|커서|작아|(?:해|으로|만)써?(?:줘|달)|치워|지워|초기화|가리|가려)"
                     r"|(?:니가|네가|너|벨로디)(?:가|좀|앞에?서?|자꾸|다)*(?:가리|가려|비켜)|앞[에을]서?(?:좀|다|자꾸)*(?:가리|가려|치워)|^(?:다시|그냥|화면)*(?:원래대로|처음(?:처럼|대로))(?:다시|좀)*(?:해|돌려|바꿔|보여)?(?:놔|줘|줄래)?$")  # said of a song's screen
PLAY_RE = re.compile(r"틀어|틀자|틀래|틀까|들려|골라|불러|들을|듣자|듣고싶|들어줘|들어볼|들어보자|재생|플레이|신청곡|다음곡|노래|음악|안무|챌린지|앨범|차트")  # with the router, a clear wish for music: "들어가죠" is none
ORDER_RE = re.compile(r"줄수있|꺼(?:져|버려)?$|그만(?:해|하자|틀어)?$|(?:탭|세션).*(?:해|시켜|둬|돌려)$")  # beside ``phrases.requests``; of tabs nobody speaks but to her
SHORT_RE = re.compile(r"다음|이전|정지|멈춰|잠깐만?|계속|다시|취소|종료|(?:소리|볼륨)(?:좀|더)*(?:줄여|키워|낮춰|높여|올려|내려|크게|작게)(?:봐|줘)?")  # after a tap nobody needs to ask whom that is for
YES_RE = re.compile(r"응|네|넵|예|그래|좋아|아니|아니요|아니오|아뇨")  # ... nor that, but anybody says it to anybody
ASKS_RE = re.compile(r"얼마|어떠|(?:있|없|했|됐|갔|왔|이|하|되|가|오|크|맞|좋|았|었|겠|거)(?:니|냐)$|(?:있|없|했|됐|갔|왔|었|았)나$|(?:는|은|인)가$|[을할갈될올]까$")  # questions by their form, beside ``phrases.asks``
TELLS_RE = re.compile(r"고있(?:어|어요|는중이야)$")  # what he does right now, told after her answer: "CGV로 가고 있어"
ANY_TALK = frozenset(("지금", "오늘", "내일", "모레", "어제", "이번", "저번", "다음", "아까", "이제", "요즘", "여기", "거기", "저기", "이거", "그거", "저거", "이것", "그것", "진짜", "정말", "그냥", "조금", "너무", "우리",
                      "나는", "내가", "네가", "니가", "그건", "이건", "저건", "그게", "이게", "저게", "그런", "이런", "그래", "아니", "근데", "그리", "그럼", "하고", "해서", "에서", "으로"))  # words that tell nothing of what is talked about

EAR = """너는 음성 비서 벨로디의 귀다. 마이크가 늘 켜져 있어서 보스가 벨로디에게 하는 말뿐 아니라 옆 사람과 나누는 대화, 방송, 노랫말도 들린다. 음성 인식은 자주 틀리니 비슷한 소리로 바로잡아 읽는다.
마지막 말이 벨로디에게 한 말이면 1, 아니면 0이다.
벨로디가 하는 일: 노래 찾고 틀고 끄기, 날씨와 시각, 세상일 찾아보기, 화면과 지도 보여 주기, 길 안내, 작업 탭과 세션 살피고 지시하기, 앱 고치기, 말동무.
1: 그런 일을 부탁하거나 묻는 말, 벨로디가 한 말이나 한 일에 대한 대답과 불만과 고침, 벨로디에게 건넨 인사나 기분 이야기. 말이 끊겼어도 그런 일에 관한 말이면 1이다.
0: 옆 사람과 먹을 것, 물건, 집안일, 아는 사람 이야기를 주고받는 말, 방송, 노랫말, 뜻이 통하지 않는 조각
예: "그 노래 말고 다른 거" 1, "내일 우산 챙겨야 하나" 1, "나 오늘 좀 힘들었어" 1, "화면이 안 바뀌는데" 1, "그건 형이 먹었잖아" 0, "양말은?" 0, "이제 들어가죠" 0, "그 사람이 그랬다니까" 0
숫자 하나만 쓴다."""


SUNG_BEFORE_S, SUNG_AFTER_S = 1.0, 5.0  # around the moment in which he is to sing: he may be early, and goes on shouting for a while
SHOUT_RE = re.compile(r"(?:예+|에+|네+|와+|우와+|워+|오+|우+|아+|야+|호+|헤이+|꺄+|앗싸|최고|좋아|yeah|yes|ye|oh|ooh|woo+|whoa|wow|hey|ho|ah)+")
SINGS = """노래 끝 무렵에 가수 벨로디가 보스에게 마이크를 내밀고 따라 부르게 했다. 그때 마이크에 들린 말이다. 음성 인식은 노래를 자주 잘못 적는다. 영어 노랫말이 한글로 적히기도 한다.
1: 부르라고 한 줄이나 그 일부를 소리 나는 대로 적은 것, 신나서 외친 소리, 노래나 가수를 두고 하는 환호
0: 나머지 모두. 노래를 끄거나 멈추거나 넘기거나 소리를 바꾸라는 말, 무엇을 묻는 말, 날씨나 시간처럼 노래와 상관없는 말. 동사 없이 짧아도 노래 줄과 소리가 닮지 않았으면 0이다.
예: 줄이 "Let it go"일 때 "레리꼬" 1, "렛 잇 고 예" 1, "신난다" 1, "내일 일정" 0, "이거 누구 노래" 0, "소리 크게" 0
숫자 하나만 쓴다."""


def _sounds(text: str) -> str:
    """Words as their single sounds, so that a syllable that was heard a little otherwise is still nearly the same."""
    return unicodedata.normalize("NFD", phrases.normalize(text))


def sung(text: str, moment: dict) -> bool | None:
    """Whether words that were heard while he was to sing are that song: True, False for an order, None when only somebody who understands them can tell."""
    said = phrases.normalize(text)
    lines = [moment["words"], *moment["lines"]]
    if len(said) >= 4 and said in {phrases.normalize(line) for line in lines}:
        return True  # "멈춰 줘" is no order when that is the line
    if phrases.called(text) or phrases.requests(text) or phrases.withdraws(text) or ORDER_RE.search(said):
        return False
    known = [_sounds(word) for line in (*lines, *moment["calls"]) for word in line.split() if phrases.normalize(word)]
    whole = "".join(known)

    def his(word: str) -> bool:
        w = _sounds(word)
        return not w or SHOUT_RE.fullmatch(phrases.normalize(word)) is not None or len(w) >= 4 and w in whole or any(SequenceMatcher(None, w, k).ratio() >= 0.75 for k in known)

    return True if all(his(word) for word in text.split()) else None


async def ask_singing(text: str, moment: dict) -> bool:
    """The same of a model, for a song that was heard as other words."""
    messages = [{"role": "system", "content": SINGS}, {"role": "user", "content": f"따라 부르라고 한 줄: {' / '.join(moment['lines'])}\n들린 말: {text}"}]
    reply = await asyncio.to_thread(model_choice.answer, "fast", messages, 2, EAR_ASIDE_S)
    if reply[:1] not in ("0", "1"):
        raise ValueError(f"neither yes nor no: {reply[:20]!r}")
    return reply[0] == "1"


async def ask_ear(text: str, turns: list[tuple[str, str]], music: bool) -> bool:
    """Whether ``text``, said after ``turns``, is meant for Velody. ``music``: a song plays, and may be what was heard."""
    talk = "\n".join(f"{'보스' if role == 'user' else '벨로디'}: {' '.join(line.split())[:120]}" for role, line in turns)
    messages = [{"role": "system", "content": EAR},
                {"role": "user", "content": f"최근 대화:\n{talk or '(없음)'}\n{'지금 노래가 나오고 있다.' if music else ''}\n마지막 말: {text}"}]
    reply = await asyncio.to_thread(model_choice.answer, "fast", messages, 2, EAR_ASIDE_S)
    if reply[:1] not in ("0", "1"):
        raise ValueError(f"neither yes nor no: {reply[:20]!r}")
    return reply[0] == "1"


@dataclass(eq=False)
class Words:
    """What was said in one go, until it is known whom it was for."""

    began: float
    heard_at: float  # when the last of them were recognised
    why: str = ""  # what tells that they are for her; "" while nothing does
    sure: bool = False  # ... and no model has a say in it
    ear: str = ""  # what the ear made of them, for the log
    text: str = ""  # as it was handed over
    line: tuple[str, str] | None = None  # in the conversation
    show: Callable[[], Any] | None = None  # puts the caption up, until it has
    unshow: Callable[[], Any] | None = None  # takes it down again
    keep: Callable[[], None] | None = None  # writes them to the memory
    asked: asyncio.Task | None = None  # the question to the ear
    asked_about: str = ""  # ... and the words it was about
    denied: bool = False  # the ear took them for somebody else's
    heard: bool = False  # the ear took them for hers
    unanswered: bool = False  # the ear was asked and has given no answer
    followed: bool = False  # they came right after her answer
    into_hers: bool = False  # said while she was speaking: what she says is no answer to them
    heard_her: float = -math.inf  # her last voice when they began: what she says to them afterwards does not make them follow her
    known: bool = False  # whether they are for her has been decided

    @property
    def weak(self) -> bool:
        """Whether nothing but the moment tells that they are for her."""
        return self.why in ("", NO_TALK) or self.why.startswith(FOLLOWS)


class SideTalk:
    """Tells for one phone what is said to Velody. ``session`` is its ``PhoneSession``."""

    def __init__(self, session):
        self.session = session
        self.speaking: Words | None = None  # what he is saying now
        self.waiting: list[Words] = []  # handed over; the router has not told yet
        self.unsettled: list[Words] = []  # for her without doubt, but he may still go on with them
        self.aside_at: float | None = None  # since when they talk among themselves
        self.for_her_at = -math.inf  # his last words to her
        self.spoke_at = -math.inf  # when the last words that turned out to be for her were recognised
        self.pressed_at = -math.inf
        self.unmuted_at = -math.inf  # what he has said before is not said to her because of that
        self.held_from = self.held_till = -math.inf  # what he begins to say between these is said while he holds the screen; the phone sends nothing between two holds
        self.tapped = False  # he has tapped, and no word of his request has been recognised yet
        self.request_began: float | None = None  # when the first sentence after the tap began
        self.told_at = -math.inf  # when it was last clear, by more than the moment, that he speaks to her
        self.refused: deque[str] = deque(maxlen=8)  # words in a tap that were not for her
        self.doubtful: deque[str] = deque(maxlen=8)  # words that nothing but the router took for hers
        self.playing: tuple[str, float, float] | None = None  # the song on the phone, where it is in seconds, and when that was

    def now(self) -> float:
        return self.session.deps.clock()

    def begins(self, reason: str) -> None:
        """The conversation is opened, or changed with the orb: he turns to her."""
        now = self.now()
        if reason == "orb_hold":
            if self.held_till < math.inf:
                self.held_from, self.held_till = now, math.inf
            return
        self.held_till = min(self.held_till, now)
        self.aside_at = None
        self.tapped, self.request_began = self.session.mode == "tap", None
        if reason == "orb_unmute":
            self.pressed_at = self.unmuted_at = now
            return
        self.for_her_at = now
        if reason.startswith("orb"):
            self.pressed_at = now

    def held(self, at: float) -> bool:
        """Whether he held the screen at that moment."""
        return self.held_from <= at < self.held_till

    @property
    def one_request(self) -> bool:
        """Whether the exchange is a tap, which is for one request, and not a hold."""
        return self.session.mode == "tap" and self.held_till < math.inf

    # ------------------------------------------------- while he sings

    def plays(self, report: dict) -> None:
        """The phone reports where its song is, four times a second."""
        self.playing = (str(report.get("track_id")), float(report.get("position_ms") or 0) / 1000, self.now()) if report.get("playing") else None

    def to_sing(self, at: float) -> dict | None:
        """The moment in which he is asked to sing, if that was at ``at``. The stage has left it with the song (``Actions.on_sing``)."""
        moment = self.session.context.get("sing")
        if not moment or self.playing is None or self.playing[0] != moment["track_id"]:
            return None
        place = self.playing[1] + at - self.playing[2]
        return moment if moment["from"] - SUNG_BEFORE_S <= place <= moment["till"] + SUNG_AFTER_S else None

    async def sings(self, text: str, began: float) -> bool:
        """Whether ``text`` is what she has asked him to sing, or his joy about it. When nobody can tell it is taken for a request, as at any other time."""
        moment = self.to_sing(began)
        if moment is None or self.session.mode != "continuous" or self.session.question is not None or self.session.deps.match_stop(text):
            return False
        song = sung(text, moment)
        if song is None and self.session.deps.singing is not None:
            try:
                song = await asyncio.wait_for(self.session.deps.singing(text, moment), EAR_ASIDE_S)
            except Exception as exc:
                log.warning("session %s nobody told whether he sings: %s", self.session.id, type(exc).__name__)
        if song:
            log.info("session %s he sings along: %r", self.session.id, text[:80])
        return bool(song)

    # ------------------------------------------------- while he speaks

    def hears(self, text: str, began: float) -> None:
        """``text`` is what has been recognised so far of what he is saying. Lets Haru answer as soon as it is for her."""
        now = self.now()
        words = self.speaking
        if words is None or now - words.heard_at > MERGING_S and began > words.heard_at or words.began == self.request_began != began:
            words = self.speaking = Words(began, now, into_hers=self.session.haru_speaks(now),  # what comes after his request is no part of it
                                          heard_her=self.session.assistant_last_voice)
        words.heard_at = now
        if words.why == THE_EAR and phrases.normalize(text) != phrases.normalize(words.asked_about):
            # Its yes was about fewer words: "고마워." alone is said to her, "고마워. 나는 설거지하고 누워 있을게" is not (1.2.0).
            words.why = ""
            if not words.into_hers:
                self.session.withhold_haru()  # what she has begun to say to the first words waits for the new verdict
        self._weigh(words, text, began if self.held(began) else words.began)
        if not words.weak:
            self._invite()
            return self._told(words)
        if self.session.deps.for_her is None:
            return self._no_ear(words)
        if words.asked is not None:
            if phrases.normalize(text) == phrases.normalize(words.asked_about):
                return  # the look ahead has read the whole sentence already: asking again would only start the wait anew
            words.asked.cancel()
        words.asked_about, words.heard, words.denied, words.unanswered = text, False, False, False  # what it has said was about other words
        words.asked = self.session._spawn(self._ask(words, text))

    def evidence(self, text: str, began: float, heard_her: float | None = None) -> tuple[str, bool]:
        """What tells without a model that ``text`` is for her, and whether that is certain."""
        session = self.session
        if self.held(began):
            return "he holds the screen", True
        if session.mode == "tap" and session.has_guests():
            return "she has just spoken to them", True
        if session.mode == "tap" and self.tapped:
            self.tapped, self.request_began = False, began
        if session.mode == "tap" and began == self.request_began:
            return "he pressed or called", True
        if phrases.called(text):
            return "her name", True
        if session.question is not None:
            return "her question waits", True
        pressed = self.pressed_at >= self.for_her_at and began >= self.unmuted_at
        if pressed and began - self.pressed_at < PRESS_S:
            return "the orb was pressed", True
        if session.deps.match_stop(text):
            return "a goodbye", True
        if pressed and self.aside_at is None and began - self.pressed_at < OPENED_S:
            return "the first words after the orb", False
        if phrases.requests(text) or ORDER_RE.search(phrases.normalize(text)):
            return "an order", False
        if self.one_request and SHORT_RE.fullmatch(phrases.normalize(text)):
            return "a word for her", False
        voice = session.assistant_last_voice if heard_her is None else heard_her  # her voice before these words began
        if (session.question_waits() or session.said.rstrip().endswith("?")) and self.for_her_at < session.said_at and began - voice < ANSWER_S:
            return "the first words after her question", False
        if self.one_request and YES_RE.fullmatch(phrases.normalize(text)):
            return A_YES, False
        talked = max(voice, self.for_her_at)
        if self.aside_at is not None and session.said_at < self.aside_at or session.music_playing:
            return "", False
        if began - talked < FOLLOW_S:
            return f"{FOLLOWS} {max(0.0, began - talked):.1f} s", False
        return "", False

    def _weigh(self, words: Words, text: str, began: float) -> None:
        """Takes what tells without a model that ``words`` are for her. That she has just spoken does not count again for words the ear has refused."""
        if words.sure:
            return
        why, words.sure = self.evidence(text, began, words.heard_her)
        if words.denied and why.startswith(FOLLOWS) and phrases.normalize(text) == phrases.normalize(words.asked_about):
            words.followed = True
        else:
            words.why = why or words.why

    async def _ask(self, words: Words, text: str) -> None:
        started = self.now()
        session = self.session
        recent = started - max(session.assistant_last_voice, self.for_her_at) < 60
        try:
            for_her = await asyncio.wait_for(session.deps.for_her(text, session.transcript[-4:] if recent else [], session.music_playing), EAR_ASIDE_S)
        except Exception as exc:
            words.ear = f"no answer from the ear ({type(exc).__name__})"
            return self._no_ear(words)
        words.ear = f"the ear says {'yes' if for_her else 'no'} in {self.now() - started:.2f} s"
        words.heard, words.denied = for_her, not for_her
        if for_her:
            self._told(words)
            self._invite()
            self._believe(words, THE_EAR)
            return
        if words.why and words.weak and not words.known:
            words.why, words.followed = "", words.why != NO_TALK
            if not words.into_hers:
                session.withhold_haru()

    def _no_ear(self, words: Words) -> None:
        words.unanswered = True
        if words.why:
            self._invite()
        if self.aside_at is None:
            self._told(words)
            self._believe(words, NO_TALK)

    async def lets_in(self, words: Words) -> bool:
        """Whether the router is to read ``words``. In a tap that has had its request, what only follows her answer waits for the ear, which has been asked while
        he spoke or as soon as the words were recognised; it takes 0.2 s, its stand-in 0.8."""
        if not self.one_request or not words.weak:
            return True
        if words.asked is not None:
            await asyncio.wait({words.asked}, timeout=EAR_S if self.aside_at is None else None)
        if words.known:
            return words.text not in self.refused
        if words.denied or not words.why and self.aside_at is not None:
            self._refuse(words)
            return False
        return True

    def _refuse(self, words: Words) -> None:
        """What was said in a tap after its request is not for her."""
        self.refused.append(words.text)
        self.judged(words.text, "none")

    def _told(self, words: Words) -> None:
        """He speaks to her: that keeps a tap open, and she falls silent for it. The answer to ``words`` may have begun before all is known about them: they do not
        cut that short, only what he says after its beginning does."""
        self.told_at = max(self.told_at, words.heard_at if words.why != A_YES else self.told_at)  # a lone yes cuts nothing when she has asked nothing
        self.session.turn.user_voice(self.now())

    def counts(self, began: float) -> bool:
        """Whether a sound of the utterance that ``began`` then is a sign of him: in a tap only until his request is over."""
        if not self.one_request or self.session.has_guests():
            return True
        return self.now() - self.for_her_at < PRESS_S if self.tapped else began == self.request_began

    def holds(self, until: float) -> bool:
        """Whether what is being said, or has just been, may still be for her, in a tap that would be over ``until`` then: a sentence of his that has begun in time is heard."""
        session, now = self.session, self.now()
        words = self.speaking
        if words is not None and now - words.heard_at > MERGING_S and not (session.boss_goes_on() and words.heard_at >= session.utterance_began):
            words = None
        if any(not words.known and not words.denied for words in self.waiting):
            return True
        if session.vad.begins and not session.vad.active and now <= until + OPENS_S:
            return True
        if session.boss_goes_on() and session.utterance_began <= until + OPENS_S:  # or what he has said is being recognised
            return words is not None or now - session.utterance_began < UNKNOWN_S  # the ear may have refused a piece of it: the whole is his to finish
        return words is not None and words.began <= until + OPENS_S and not words.denied

    @property
    def weighing(self) -> bool:
        """Whether the ear has yet to tell whom the last words were for."""
        return any(words.weak and words.asked is not None and not words.asked.done() for words in self.open_words())

    @property
    def others_talk(self) -> bool:
        """Whether they talk among themselves in a tap that has had its request: she waits for no pause of theirs."""
        words = self.speaking if self.speaking is not None and self.now() - self.speaking.heard_at < MERGING_S else None
        return self.one_request and (self.aside_at is not None or words is not None and words.denied) and (words is None or words.weak)

    def last_words(self) -> float:
        """When he last said something that is for her, or may be: to that she owes an answer."""
        at = self.session.words_at
        return self.spoke_at if self.aside_at is not None and self.aside_at >= at else at

    def turned_to_her(self) -> bool:
        return self.speaking is not None and bool(self.speaking.why)

    def vouches(self, text: str) -> bool:
        """Whether ``text`` is for her with enough certainty to work for him, or to ask him for his leave."""
        words = next((words for words in self.waiting if words.text == text), None)
        return self._vouched(words) if words is not None else text not in self.doubtful

    def _vouched(self, words: Words) -> bool:
        """An ear that gives no answer takes nothing from him, but in a tap in which they talk among themselves."""
        if words.sure or words.heard or not words.weak and words.why != THE_ROUTER:
            return True
        return words.unanswered and not (self.one_request and self.aside_at is not None)

    def _believe(self, words: Words, why: str) -> None:
        if words.known or words.why:
            return
        words.why = why
        self._invite()
        if words.show is not None:
            show, words.show = words.show, None
            show()

    def _invite(self) -> None:
        self.session.invited_at = self.now()

    @property
    def undecided(self) -> bool:
        """Whether what Haru says now may be the answer to something that turns out to be for her."""
        return self.weighing or any(not words.why for words in self.open_words())

    def open_words(self) -> list[Words]:
        """What the router has not read yet. What Haru says to it is written down after it."""
        words = self.speaking
        return [*self.waiting, words] if words is not None and self.now() - words.heard_at < MERGING_S else self.waiting

    # --------------------------------------------- once he has finished

    def handed_over(self, text: str, line: tuple[str, str], show: Callable[[], Any], keep: Callable[[], None], typed: bool,
                    unshow: Callable[[], Any] | None = None) -> Words:
        """``text`` goes to the router. ``show`` puts the caption up and ``keep`` writes the words to the memory; both are
        called when it is known that they are for her. ``typed``: they did not come through the microphone."""
        if typed:
            words = Words(self.now(), self.now(), "typed", True)
        else:
            words = self.speaking or Words(self.now(), self.now(), heard_her=self.session.assistant_last_voice)
            self.speaking = None
            self._weigh(words, text, words.began)
        for some in (self.refused, self.doubtful):
            while text in some:
                some.remove(text)  # he says it now, whoever has said it before
        words.text, words.line, words.show, words.keep, words.unshow = text, line, show, keep, unshow
        if words.why:
            words.show = None
            show()
        if not words.sure:
            self.waiting.append(words)
        elif handover.is_over():
            self._for_her(words, "")
        else:
            self.unsettled.append(words)
            self._once_over(lambda: self._for_her(words, ""))
        return words

    # He may go on with his sentence (``handover``): until it is over nothing is written down, and he has not turned to her or away.

    def _once_over(self, do: Callable[[], Any]) -> None:
        async def then():
            await handover.sentence_over()
            do()

        self.session._spawn(then())

    def taken_back(self, line: tuple[str, str], answered: bool) -> None:
        """He goes on, and ``line`` was only the beginning. What she has ``answered`` of it was for her; else it is forgotten."""
        for words in [words for words in [*self.waiting, *self.unsettled] if words.line is line]:
            if answered:
                self._for_her(words, "answered")
            else:
                self._forget(words)

    def _forget(self, words: Words) -> None:
        for some in (self.waiting, self.unsettled):
            if words in some:
                some.remove(words)
        if words.asked is not None:
            words.asked.cancel()
        words.known = True

    async def reads(self, text: str, kind: str) -> bool:
        """``judged``, once his sentence is over. When something tells already that the words are for her, the answer need not wait."""
        words = next((words for words in self.waiting if words.text == text), None)
        if words is None:
            return text not in self.refused
        if words.weak and words.asked is not None:
            await asyncio.wait({words.asked})  # the ear is seldom slower than the router
        if not handover.is_over() and self._hers(words, kind):
            self._believe(words, THE_ROUTER)
            self._once_over(lambda: self.judged(text, kind))
            return True
        await handover.sentence_over()
        return self.judged(text, kind)

    def done_with(self, text: str) -> None:
        """The request made of ``text`` has ended."""
        if handover.is_over():
            self.judged(text, "done")
        else:
            self._once_over(lambda: self.judged(text, "done"))

    def _hers(self, words: Words, kind: str) -> bool:
        if words.why or kind == "none":
            return words.why == THE_EAR or kind != "none"
        if words.denied and self.one_request:
            return False  # the ear has taken its time
        if kind in WORKS:
            return self._vouched(words)
        song = kind in ("music", "play") and PLAY_RE.search(phrases.normalize(words.text)) is None
        if words.denied and (kind == "wish" or kind == "chat" and not (words.followed and TELLS_RE.search(phrases.normalize(words.text)))
                             or kind in LOOKED_UP and not (phrases.needs_checking(words.text) or ASKS_RE.search(phrases.normalize(words.text)) or self._goes_on_about(words))):
            return False
        # While they talk among themselves an ear that has not answered speaks for no song either.
        return not song or not (words.denied and not words.followed or self.aside_at is not None)

    def _goes_on_about(self, words: Words) -> bool:
        """Whether ``words`` name something the talk with her has just been about: "쿠키 영상" after an answer about that."""
        waiting = [other.line for other in self.waiting]
        talk = phrases.normalize(" ".join(line[1] for line in self.session.transcript if not any(line is other for other in (words.line, *waiting)))[-600:])
        stems = (word[:n] for word in map(phrases.normalize, words.text.split()) for n in range(len(word), max(1, len(word) - 3), -1))
        return any(stem in talk and stem not in ANY_TALK for stem in stems)

    def judged(self, text: str, kind: str) -> bool:
        """The router has read ``text``: ``none`` is side talk, ``wish`` changes how the song's screen looks, ``play`` starts another one. Words whose request ends without that were for her.
        Returns whether they are."""
        words = next((words for words in self.waiting if words.text == text), None)
        if words is None:
            return text not in self.refused
        if kind == "music" and self.session.music_playing and not words.why:
            return True  # an order or a wish: what it does will tell
        self.waiting.remove(words)
        if words.asked is not None:
            words.asked.cancel()
        if kind == "wish" and not words.why:
            words.why = "it names what to change" if WISH_RE.search(phrases.normalize(text)) else ""
            words.denied, words.followed = not words.why, False  # "퓨어 차일드가 잘하는 편이네" asks for nothing, whether the ear was there or not
        if self._hers(words, kind):
            self._for_her(words, kind)
            return True
        self.aside_at = self.now()
        session = self.session
        session.transcript[:] = [line for line in session.transcript if line is not words.line]
        if session.assistant_last_voice > words.began:
            session.assistant_text, session.said_aside = "", True  # what she says to it is no part of the conversation either
        if words.unshow is not None:
            words.unshow()
        words.known = True
        self._tell(words, "side talk", kind)
        return False

    def _for_her(self, words: Words, kind: str) -> None:
        self._forget(words)
        vouched, self.aside_at = self._vouched(words), None
        self.for_her_at = max(self.for_her_at, words.heard_at)
        self.spoke_at = max(self.spoke_at, words.heard_at)
        if not words.why:
            words.known = False
            self._believe(words, THE_ROUTER)
        words.known = True
        if self.session.mode == "tap":
            self._told(words)
        if not vouched:
            self.doubtful.append(words.text)
        words.keep()
        self._tell(words, "for her", kind)

    def _tell(self, words: Words, what: str, kind: str) -> None:
        log.info("session %s %r is %s: %s", self.session.id, words.text[:80], what,
                 "; ".join(filter(None, (words.why or "nothing speaks for her", words.ear, kind and f"the router says {kind}"))))
