"""Conversation support: the microphone stays open and Velody makes no sound at all. She writes down what is said around him, knows what kind of place it is, and
shows him what helps as cards above whatever is on the screen (``stage/cards.py``).

Mute and this mode are two different things. Mute says whether the microphone is open; this mode says what she does with what she hears. Muted, the record rests and goes
on when he unmutes. While he holds the screen of a muted phone, what he says is for her, and she answers with a card.

What is heard here goes a way of its own (``listen``): it never reaches the talk with him, the router or anything that can act, so nothing that somebody says in a meeting
can become an order. Whoever wants to be heard by her says her name, and even then she only looks things up. Silence is kept in one place, ``PhoneSession.send_audio`` and
``send_json``: whatever asks for a sound while the mode is on, none leaves the gateway.

Every step is logged, so that it can be seen afterwards whether the mode works: what arrived, what was dropped and why, what was looked at and which card came or was held
back. A log line says how long, how many and what kind, and never a word that was said."""

from __future__ import annotations

import asyncio
import contextlib
import json
import logging
import re
import time
import uuid
from collections import Counter, deque
from typing import Any, Awaitable, Callable

import numpy as np

import growth
import phrases
import scripture
from haru_realtime import FRAME_SECONDS, SAMPLE_RATE
from support_store import DAY_S, WORTH_CHARS

log = logging.getLogger("velody.support")

MENU = {"worship": "Worship", "meeting": "Meeting", "lecture": "Lecture", "singing": "Singing", "driving": "Driving", "talk": "Conversation"}
SITUATIONS = {"worship": "예배", "meeting": "회의", "lecture": "강의", "singing": "노래하는 자리", "driving": "차 안", "talk": "대화"}
# How he may call them himself. The first that occurs in his words counts.
CALLED = (("worship", r"예배|교회|미사|성당|기도회|설교|수련회"), ("meeting", r"회의|미팅|면접|상담|협의"), ("lecture", r"강의|수업|강연|세미나|발표|컨퍼런스|학회"),
          ("singing", r"노래방|합창|콘서트|공연"), ("driving", r"운전|차\s?안|차에서|드라이브"), ("talk", r"대화|수다|식사|모임|카페|친구|가족"))

QUIET_FRAMES, LONG_S, MOST_S = 4, 7.0, 15.0  # an utterance ends with a pause; a long one with the first breath, so that cards do not wait for the end of a speech
GAP_S = 20 * 60  # so long without a word, and the next words begin a new record
LOOK_S = 7.0  # she looks for something helpful no more often than this
LOOK_CHARS = 24  # ... and at once only when so much has been said since
LULL_S = 6.0  # ... or when no other words have come
QUIET_S = 2.0  # ... or when nobody has made a sound: a line comes only when it has been spoken to its end, so that no words are not yet silence
BETWEEN_S = 25.0  # between two cards nobody has asked for
POINT_S = 5.0  # ... and before one that notes a decision: those come one after the other
SELDOM_S = 240.0  # ... of a kind that he mostly puts away (``growth.habits``)
AGAIN_S = 45 * 60  # the same thing is not explained again for so long
ANNOUNCED_S = 120.0  # a passage or a hymn that is named again after so long is shown again
SUM_LATER_S = 3 * 86400  # a record without a summary gets one as long as it is not older than this
CONTEXT_LINES = 14
VOICES = ("speech", "singing", "hymn", "sermon", "meeting", "chat", "crowd")  # sounds in which somebody says something
SURE, UNSURE = 0.75, 0.45
WITHIN_S = 7.0
LOOK_TOKENS = 500
LOOKED_UP = ("answer", "term", "person", "thing", "number", "song")  # a model that chooses quickly is sure of false things: these never stand on its word alone
MODEL_KINDS = ("answer", "term", "person", "thing", "number", "point", "song", "order", "unclear")  # the kinds of card that the model is told of

_MODE = r"(?:대화|회의|예배|조용히)\s*(?:지원|도우미|기록)\s*(?:모드)?"
_OFF = re.compile(_MODE + r"\s*(?:를|을|는|은|좀)?\s*(?:이제\s*)?(?:꺼|끄|끝|종료|중지|그만|멈춰|나가|해제)")
_ON = re.compile(_MODE + r"\s*(?:를|을|는|은|로|좀)?\s*(?:켜|켤|시작|틀어|들어가|해\s?줘|부탁|on\b|온$|전환|바꿔)", re.IGNORECASE)
_SELF = re.compile(r"(?:대화|조용히)\s*(?:지원|도우미|기록)\s*(?:모드)?")  # its own name says nothing about the occasion
_NOT = re.compile(r"(?:켜|끄|꺼|하|시작하|종료하)지\s*(?:마|말|않)|말아|말고")
_ASKS = re.compile(r"(?:이|저|그|요|이런|그런)?\s?(?:게|거|건|것은|것이|사람(?:은|이)?|분(?:은|이)?|말(?:은|이)?|단어(?:는|가)?|[가-힣A-Za-z0-9]+(?:이|가|은|는|란|이란))\s*(?:도대체|대체)?\s*"
                   r"(?:뭐|뭔|무엇|누구|무슨\s?(?:뜻|말|의미)|어떤\s?(?:거|뜻|의미|사람))[가-힣]{0,6}\s*[?.!]?\s*$")
_CLOSE = re.compile(r"(?:카드|이거|그거|화면)?\s*(?:닫아|치워|내려|없애)")
_SUMMARY = re.compile(r"요약|정리해")
_HINT = re.compile(r"(?:지금|여기|이제|오늘)[^?]*(?:중이|이야|야$|이에요|예요|입니다|왔어|시작|자리)")

LOOK = """You sit silently beside a Korean man, 보스, and listen to what is said around him. You never speak. You may lay one small card on his phone when it truly helps him to follow or take part.
You get the last lines as a speech recogniser wrote them (it mishears names and foreign words: read what was meant), what the place sounds like, and what has been shown already.
Answer with JSON only:
{"situation": "worship"|"meeting"|"lecture"|"singing"|"driving"|"talk"|"", "sure": 0..1, "new": ..., "found": {"question": "", "figure": "", "settled": "", "song": "", "names": [[name, "all"|"told"|"few"], ...]}, "card": null | {"kind": ..., "term": ..., "search": true|false, "query": ..., "wiki": {"ko": ..., "en": ...} | null, "ask": ..., "see": true|false, "sum": {"expr": ..., "unit": ...}, "text": ...}}

situation: what kind of occasion this is, from the words, the sound and his own hint. "" when the lines do not tell. sure: how certain you are. A sermon, prayers and hymns are worship; people who settle something about work are a meeting; one who explains to many is a lecture.

new: the lines under NEW, copied word for word, at most 200 characters.
found: what is in "new", a few words for each; "" or [] when there is nothing. What was said BEFORE has been dealt with, its questions, figures, decisions and names too: it only tells you what the new lines are about.
- question: a question of fact that nobody there has answered. Not what only the people there can know or decide.
- figure: a figure, sum, date or year that is said or wanted. Check it with what you know, and write what was said and what is right: "1초에 3만 km라고 함, 30만 km가 맞음". Of one that has to be worked out write how, in digits and without the result: "300000000*0.042/12". Read spoken numbers with care: 팔십사 is 84, 만 이천 is 12000. "" when it is right or cannot be checked.
- settled: only in a meeting: what was just decided, or who took on what. Not a proposal.
- song: which song or hymn it is, when the lines in brackets are its words; "?" when you do not know it.
- names: every technical term, abbreviation, foreign word, person, company, product, work and place in them, also one that falls in passing, each with who knows it: "all": most adults in Korea know what or who it is (삼성전자, 이순신, 유튜브, MRI); "told": the lines themselves say what it is; "few": an educated man outside that field could not say it.

card: about the one thing in found that helps most: a question before a wrong figure, that before what was settled, that before a song, that before a name that "few" know and that matters to the talk. A name that "all" know or that was "told" gets none. null when nothing is left, and when they joke or chat and the name is only part of the fun.
- "answer": somebody asks something that has an answer in the world and nobody has given it yet. "이게 뭐야?", "그 사람이 누구야?" is about what the lines before name.
- "term": a technical term, abbreviation or foreign word that an educated man outside the field does not know. Nothing he uses himself.
- "person", "thing": a public person, or a company, product, work or place, when what it is matters to the talk.
- "number": a figure, sum, date or claim that is wrong or needs to be worked out.
- "point": only in a meeting: something was just decided or somebody took on a task. term is what, text is what and until when, and who only when a name was said ("금요일까지 받아 오기로 했어요.").
- "song": the lines are the words of a song that is sung or played there, and you know or suspect which.
Lines in brackets are sung.
No card for small talk, for everyday words, for private matters, for what the lines explain themselves, for lyrics as such, or for anything in "shown". Garbled lines give no card.

term: the bare name of the thing, corrected, in Korean, at most 18 characters; of a question or a figure what it is about. It stands large on the card.
search: false only for "point" and when there is a sum. For everything else true, however sure you are: also for a year, a height or a meaning.
query: what to type into a web search to find that out, 2 to 6 words, with its field when the word has several meanings ("언더필 반도체 공정"). For "song" the heard words. Strangers read it: nothing about the people here, no names of theirs, firms, amounts or illnesses. "" when search is false, and for the weather, prices of stocks and currencies, ways, and places near him, which have sources of their own.
wiki: the exact titles of its articles in the Korean and the English Wikipedia, as far as there are any; else null.
ask: the question to look up, complete by itself, in Korean.
see: true for a person, product, company, place or thing of which a real picture helps.
sum: only for a figure that can be worked out from figures in the lines; leave it out otherwise. expr is the whole calculation in digits with + - * / ( ), unit is what it comes to (원, %, 시간 ...). Never work it out yourself, and never write a result.
text: only for "point"; leave it out otherwise. One short Korean sentence in 해요체, at most 60 characters, that says it."""

ASKED = """\nThe last line was said to you, or asks what something is. "벨로디" in it is your name, by which he calls you, and never what he asks about. It gets a card whatever the rules above say: kind "answer", also when it is about a figure. \
When it asks you to do something (send, enter, play, call, buy, change) and not to find out or show something, kind is "order", whatever it is about. \
"이게", "그거", "그 사람" mean the last thing or person named in BEFORE that fits, and the card is about that one. Only when none is named there the kind is "unclear" and term is "". A word that you do not know is not unclear: it is looked up. "여기" and "근처" are where he is now, which is known.
"earlier" is what was said on other days. When he asks about that, the answer from it stands whole in text, with the day; otherwise leave it aside. search is false only for such an answer and when there is a sum. For every other answer it is true, however sure you are: also for a year, a height or a meaning."""

NOTES = """You write the minutes of what was said around a Korean man, from the lines of a speech recogniser, which mishears words. Write in Korean, in short complete sentences (합니다체).
Use only what the lines say. Nothing is added, guessed or judged; names that are unclear are left out. If something was left open, say that it is open. Speakers are not known: never claim who said what unless the lines name him.
Answer with JSON only: {"title": at most 24 characters, "overview": 1 to 3 sentences, "points": [the conclusions and most important statements, at most 7], "details": [{"topic": ..., "text": ...}, at most 8], "next": [what somebody is to do, with who and when if it was said, else []]}"""

DAY = """You write the account of one day of a Korean man, 보스, from what was said around him while conversation support was on, so that he can see later what happened that day.
You get the occasions of the day in their order, each headed by its time: some as their minutes, others as the lines of a speech recogniser, which mishears words. Write in Korean, in short complete sentences (합니다체).
Use only what you get. Nothing is added, guessed or judged; names that are unclear are left out. Speakers are not known: never claim who said what unless the lines name him.
Answer with JSON only: {"title": at most 24 characters, "overview": 2 to 4 sentences that tell how the day went, "points": [what happened and what was talked about that matters, in the order of the day, at most 12, each one short sentence that begins with its time of day, such as "오전 9시"], "next": [what was still to be done when the day was over, such as a promise, an appointment or a task with a date, with who and when if it was said, else []]}"""


def wish(text: str) -> bool | None:
    """Whether ``text`` asks for the mode (True), wants to be rid of it (False), or says nothing about it (None)."""
    if _NOT.search(text):
        return None
    return False if _OFF.search(text) else True if _ON.search(text) else None


def occasion(text: str) -> str:
    """What the words that turn the mode on tell about where he is: "지금 회의 중이니까 대화 지원 켜 줘", "예배 도우미 켜"; "" when nothing."""
    rest = _SELF.sub("", text).strip()
    return rest if situation_in(rest) else ""


def asks(text: str) -> bool:
    """Whether ``text`` asks what or who something is."""
    return _ASKS.search(text) is not None


def situation_in(words: str) -> str:
    """The situation that he names in his own words, "" when he names none."""
    return next((key for key, called in CALLED if re.search(called, words)), "")


def from_song(text: str, lyrics: str) -> bool:
    """Whether what was heard are words of the song that plays. The recogniser spells them a little differently, so pairs of letters are compared."""
    said, sung = phrases.normalize(text), phrases.normalize(lyrics)
    pairs = {said[i:i + 2] for i in range(len(said) - 1)}
    return bool(pairs) and sum(pair in sung for pair in pairs) >= 0.7 * len(pairs)


def recited(text: str, words: str) -> bool:
    """Whether the recogniser has only said the words it was given: that is what it makes of noise."""
    rest, given = phrases.normalize(text), [phrases.normalize(word) for word in words.split(",") if phrases.normalize(word)]
    found = [word for word in given if word in rest]
    for word in found:
        rest = rest.replace(word, "")
    return len(found) > 1 and len(rest) < 4


def parsed(answer: str) -> dict:
    start, end = answer.find("{"), answer.rfind("}")
    try:
        found = json.loads(answer[start:end + 1]) if start >= 0 else {}
    except ValueError:
        return {}
    return found if isinstance(found, dict) else {}


class Support:
    """The mode for one phone. ``ask(role, system, user, max_tokens, within)`` is a language model, ``sense(audio)`` tells what a stretch of sound sounds like."""

    def __init__(self, session, store, stage, ask: Callable[..., Awaitable[str]], sense: Callable[[np.ndarray], Awaitable[dict]] | None = None, *,
                 now: Callable[[], float] = time.time):
        self.session, self.store, self.stage, self.ask, self.sense, self.now = session, store, stage, ask, sense, now
        kept = store.mode(session.device)
        self.on: bool = kept["on"]
        self.situation: str = kept["situation"]
        self.hint: str = kept["hint"]
        self.told = bool(self.hint and situation_in(self.hint))  # he has said himself what this is
        self.record: str | None = None
        self._sounds: deque[dict[str, float]] = deque(maxlen=5)  # what the last utterances sounded like, name -> 0..1
        self._vad = session._new_vad()
        self._vad.end_frames, self._vad.max_frames = QUIET_FRAMES, round(MOST_S / FRAME_SECONDS)
        self._began = 0.0
        self._heard: asyncio.Queue[tuple[np.ndarray, float, bool]] = asyncio.Queue(maxsize=32)
        self._lines: deque[tuple[float, str, str]] = deque(maxlen=60)  # (when, kind, text)
        self._fresh: list[str] = []  # what nobody has looked at yet
        self._spoken_at = 0.0  # when the last of it came
        self._voice_at = 0.0  # when somebody was last heard to speak
        self._asked = ""  # a line that was meant for her and waits for its card
        self._news = asyncio.Event()
        self._looked_at = self._card_at = 0.0
        self._kinds_at: dict[str, float] = {}
        self._shown: dict[str, float] = {}  # what has been explained, and when
        self._guess = ("", 0)  # the last situation the model saw, and how often in a row
        self._habits: dict[str, str] = {}
        self._named: deque[str] = deque(maxlen=12)  # what the cards of this occasion were about
        self._put: set[str] = set()  # situations he was asked about in this record
        self._days: set[float] = set()  # days whose account is being written
        self._tasks: set[asyncio.Task] = set()
        self._workers: list[asyncio.Task] = []
        self._tally: Counter[str] = Counter()  # how much of each thing has happened since the mode was on, for the log
        self._since = 0.0
        if self.on:
            log.info("session %s conversation support goes on (it was on before)", session.id)
            self._begin()
        self._spawn(self._pick_up())

    # ------------------------------------------------------------- on and off

    async def switch(self, on: bool, hint: str = "") -> None:
        if on == self.on:
            if on and hint:
                await self.place(hint)
            return self.tell_stage()
        self.on = on
        log.info("session %s conversation support %s", self.session.id, "on" if on else "off")
        if on:
            self.situation, self.hint, self.told = situation_in(hint), hint, bool(situation_in(hint))
            self._keep()
            self._begin()
            await self.session.goes_silent()
            return self.tell_stage()
        self.flush()
        self._keep()
        self.tell_stage()
        self._spawn(self._wind_up())
        await self.session.may_speak()

    async def _wind_up(self) -> None:
        """The last words are still being recognised when he turns it off; then the record is complete."""
        with contextlib.suppress(TimeoutError):
            await asyncio.wait_for(self._heard.join(), 10)
        if self.on:
            return  # he has turned it on again: it is the same occasion
        self._report("off")
        record, self.record = self.record, None
        self._forget_talk()
        if notes := await self._finish(record):
            await self._show_notes(record, notes)
        self.tell_stage()

    def _begin(self) -> None:
        self._tally, self._since = Counter(), self.now()
        if not self._workers:
            self._workers = [asyncio.create_task(self._guarded(work)) for work in (self._understand, self._watch)]

    def _report(self, what: str) -> None:
        """One line that sums up the mode since it was turned on."""
        tally = self._tally
        log.info("session %s conversation support %s after %.0f s: %.0f s of sound, %d lines written, %d not written down, %d looks (%d failed), %d cards", self.session.id, what,
                 self.now() - self._since, tally["frames"] * FRAME_SECONDS, tally["lines"], tally["dropped"], tally["looks"], tally["failed"], tally["cards"])

    async def _pick_up(self) -> None:
        """The record that was open when the line or the gateway went away goes on; older ones are completed."""
        goes_on = await asyncio.to_thread(self.store.open_record, self.session.device, self.now() - GAP_S) if self.on else None
        if goes_on and self.record is None:
            self.record = goes_on
            self._lines.extend((line["at"], line["kind"], line["text"]) for line in (await asyncio.to_thread(self.store.lines, goes_on))[-CONTEXT_LINES:])
        for old in await asyncio.to_thread(self.store.unfinished, self.session.device, self.now() - SUM_LATER_S):
            if old != self.record:
                await self._finish(old)
        self.tell_stage()

    async def touched(self, do: str, value: str) -> None:
        """What he does with it on the screen."""
        log.info("session %s support: touched %.12s", self.session.id, do)
        if do == "on":
            await self.switch(True, value)
        elif do == "off":
            await self.switch(False)
            if value:
                await self.session.unheard(value, touched=True)
        elif do == "situation":
            await self.place("", value)
        elif do == "hint":
            await self.place(value)
        elif do == "summary":
            await self.sum_up()
        elif do == "day":
            await self.sum_day(float(value))
        elif do == "ask" and value.strip() and self.on:
            await self.heard(value.strip(), self.now(), held=True)

    def close(self) -> None:
        """The phone has gone. The record stays open: he may be back in a second."""
        if self.on:
            self._report("still on, the phone has gone")
        for task in (*self._workers, *self._tasks):
            task.cancel()
        self._workers = []

    def _keep(self) -> None:
        self.store.set_mode(self.session.device, self.on, self.situation, self.hint)

    def _spawn(self, work) -> asyncio.Task:
        task = asyncio.create_task(work)
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)
        task.add_done_callback(lambda t: t.cancelled() or t.exception() and log.error("session %s support failed", self.session.id, exc_info=t.exception()))
        return task

    async def _guarded(self, work: Callable[[], Awaitable[None]]) -> None:
        while True:
            try:
                await work()
            except asyncio.CancelledError:
                raise
            except Exception:
                log.exception("session %s support: %s crashed and begins again", self.session.id, work.__name__)
                await asyncio.sleep(0.5)

    def tell_stage(self) -> None:
        listening = self.session.mode != "idle"
        self.stage.support(self.session.device, {"on": self.on, "listening": listening, "situation": self.situation, "label": MENU.get(self.situation, ""),
                                                 "hint": self.hint, "record": self.record or "", "situations": MENU})

    # ---------------------------------------------------------------- hearing

    def listen(self, frame: np.ndarray, held: bool = False) -> None:
        """One frame of the microphone. ``held``: he holds the screen of a muted phone, so the words are for her."""
        if not self._tally["frames"]:
            log.info("session %s support: sound from the microphone arrives", self.session.id)
        self._tally["frames"] += 1
        was, now = self._vad.active, self.now()
        done = self._vad.feed(frame)
        if self._vad.active:
            self._voice_at = now
            if not was:
                self._began = now
        if self._vad.active and self._vad.quiet >= 2 and now - self._began > LONG_S:
            done = [piece] if (piece := self._vad.flush()) is not None else []
        for audio in done:
            self._queue(audio, held)

    def flush(self, held: bool = False) -> None:
        """Nothing more comes for now: what he was saying is complete."""
        if (audio := self._vad.flush()) is not None:
            self._queue(audio, held)

    def _queue(self, audio: np.ndarray, held: bool) -> None:
        if self._heard.full():
            log.warning("session %s support: recognition is too slow, %d s were not written down", self.session.id, len(self._heard.get_nowait()[0]) // SAMPLE_RATE)
            self._tally["dropped"] += 1
        self._heard.put_nowait((audio, self._began, held))

    async def _feel(self, audio: np.ndarray) -> dict[str, float]:
        """What it sounds like; {} when nobody can tell, and then the words must do."""
        try:
            return await self.sense(audio) if self.sense is not None else {}
        except Exception as exc:  # noqa: BLE001
            log.info("no sense of the place: %s", type(exc).__name__)
            return {}

    @property
    def sounds(self) -> dict[str, float]:
        """What the place sounds like."""
        return {name: sum(one.get(name, 0.0) for one in self._sounds) / len(self._sounds) for name in (self._sounds[-1] if self._sounds else ())}

    async def _understand(self) -> None:
        while True:
            audio, began, held = await self._heard.get()
            try:
                await self._read(audio, began, held)
            finally:
                self._heard.task_done()

    async def _read(self, audio: np.ndarray, began: float, held: bool) -> None:
        feeling = asyncio.create_task(self._feel(audio))
        seconds, started = len(audio) / SAMPLE_RATE, time.monotonic()
        try:
            wav, overhear, words = self.session.as_wav(audio), self.session.deps.overhear, self._likely()
            text = phrases.without_fillers((await (overhear(wav, words) if overhear is not None else self.session.deps.transcribe(wav))).strip())
        except Exception as exc:  # noqa: BLE001
            self._tally["dropped"] += 1
            log.warning("session %s support: not understood: %s", self.session.id, exc)
            return
        sounds = await feeling
        dropped = ("the recogniser found no words" if not text else "a phrase the recogniser makes up" if phrases.is_hallucination(text)
                   else "only the words the recogniser was given" if recited(text, words)
                   else "nobody's voice in the sound" if sounds and max(sounds.get(voice, 0.0) for voice in VOICES) < 0.1 else "")  # to a piano alone the recogniser says "아멘"
        if dropped:
            self._tally["dropped"] += 1
            log.info("session %s support: %.1f s of sound not written down (%s)", self.session.id, seconds, dropped)
            return
        log.info("session %s support: %.1f s of sound understood in %.1f s: %d characters", self.session.id, seconds, time.monotonic() - started, len(text))
        self._sounds.append(sounds)
        if self.session.deps.memory is not None:
            text = await asyncio.to_thread(self.session.deps.memory.apply_corrections, text)
        await self.heard(text, began, held, sounds)

    def _likely(self) -> str:
        """Names and terms of this occasion, which are said again: those of the last cards and of his own hint. A recogniser that does not know them hears others."""
        return ", ".join(dict.fromkeys((*self._named, *([self.hint] if self.hint else ()))))[:200]

    async def heard(self, text: str, at: float, held: bool = False, sounds: dict[str, float] | None = None) -> None:
        """Words were said near him at ``at``. ``sounds``: what they sounded like."""
        if not self.on:
            return await self._write(text, at, "said")  # the last ones before he turned it off
        called = held or phrases.called(text)
        if (on := wish(text)) is False and (called or len(phrases.normalize(text)) < 24):
            return await self.switch(False)
        own = not called and from_song(text, self.session.lyrics_now())
        singing = (sounds or {}).get("singing", 0.0)
        sung = own or not called and singing > 0.45 and singing > (sounds or {}).get("speech", 0.0)
        await self._write(text, at, "song" if sung else "asked" if called else "said")
        if own or on or sung and self.session.music_playing:
            return
        if called and await self._told_to(phrases.without_call(text).strip()):
            return
        self._spawn(self._announced(text))
        if called or asks(text):
            self._asked = text
        self._fresh.append(f"({text})" if sung else text)
        self._spoken_at = self.now()
        self._news.set()

    async def _write(self, text: str, at: float, kind: str) -> None:
        if self.record is not None and self._lines and at - self._lines[-1][0] > GAP_S:
            self._new_record()
        if self.record is None:
            self.record = await asyncio.to_thread(self.store.begin, self.session.device, at)
            await asyncio.to_thread(self.store.place, self.record, self.situation, self.hint)
            self.tell_stage()
        self._lines.append((at, kind, text))
        await asyncio.to_thread(self.store.line, self.record, at, text, kind)
        self._tally["lines"] += 1
        log.info("session %s support: line written (%s, %d characters) in record %s", self.session.id, kind, len(text), self.record)

    def _new_record(self) -> None:
        """What is said now has nothing to do with what was said long ago."""
        record, self.record = self.record, None
        self._forget_talk()
        if not self.told:
            self.situation = ""
        self._spawn(self._finish(record))

    def _forget_talk(self) -> None:
        self._lines.clear()
        self._named.clear()
        self._put.clear()
        self._fresh, self._guess = [], ("", 0)

    def busy(self) -> bool:
        """Whether somebody talks here: a new version can wait."""
        return self.on and bool(self._lines) and self.now() - self._lines[-1][0] < 90

    async def _told_to(self, order: str) -> bool:
        """What he says to her by name that needs no model. Returns whether that was all."""
        if _SUMMARY.search(order):
            self._spawn(self.sum_up())
        elif _CLOSE.search(order) and len(order) < 14:
            self.stage.card_away(self.session.device)
        elif _HINT.search(order) and situation_in(order):
            await self.place(order)
        else:
            return False
        return True

    # -------------------------------------------------------------- situation

    async def place(self, words: str, key: str | None = None) -> None:
        """He says himself where he is, in his own words or by a button (``key``; "" is "no, it is not that")."""
        self.hint = words.strip()[:200] or self.hint
        named = situation_in(words) if key is None else key
        if named or key is not None:
            self.situation, self.told = named, bool(named)
        self._guess = ("", 0)
        await self._placed("he said so")

    async def _placed(self, why: str) -> None:
        log.info("session %s situation %s (%s)", self.session.id, self.situation or "unknown", why)
        await asyncio.to_thread(self._keep)
        if self.record:
            await asyncio.to_thread(self.store.place, self.record, self.situation, self.hint)
        self.tell_stage()

    async def _guessed(self, key: str, sure: float) -> None:
        """The model takes this for ``key``. One look can be wrong: only the same answer twice changes anything, and when it stays unsure he is asked, once."""
        if self.told or key not in SITUATIONS or key == self.situation:
            self._guess = ("", 0)
            return
        self._guess = (key, self._guess[1] + 1 if self._guess[0] == key else 1)
        if self._guess[1] < 2:
            return
        if sure >= SURE:
            self.situation = key
            await self._placed(f"heard, {sure:.2f}")
        elif sure >= UNSURE and key not in self._put and not self.situation:
            self._put.add(key)
            name = SITUATIONS[key]
            await self.show({"kind": "situation", "title": f"지금 {name}인가요?", "text": "맞으면 그 자리에 맞는 카드를 보여 드릴게요.",
                             "buttons": [{"label": "맞아요", "do": "situation", "value": key}, {"label": "아니에요", "do": "situation", "value": ""}]})

    # ------------------------------------------------------------------ cards

    async def _watch(self) -> None:
        """Looks at what has been said as soon as there is enough of it or nobody goes on, and at once at what was asked. Closes a record in which nobody speaks any more."""
        while True:
            with contextlib.suppress(TimeoutError):
                await asyncio.wait_for(self._news.wait(), max(0.01, self._due()) if self._fresh else 30)
            self._news.clear()
            if self._fresh and (self._asked or self._due() <= 0):
                new, self._fresh, asked, self._asked = self._fresh, [], self._asked, ""
                self._looked_at = self.now()
                await self._look(new, asked)
            elif self.record and self._lines and self.now() - self._lines[-1][0] > GAP_S:
                self._new_record()
                self.tell_stage()

    def _due(self) -> float:
        """In how many seconds what was said is worth a look."""
        enough = sum(map(len, self._fresh)) >= LOOK_CHARS
        ready = self._spoken_at if enough else min(self._spoken_at + LULL_S, max(self._spoken_at, self._voice_at) + QUIET_S)
        return max(self._looked_at + LOOK_S, ready) - self.now()

    async def _look(self, new: list[str], asked: str) -> None:
        tally = self._tally  # of the time in which this look began
        tally["looks"] += 1
        try:
            view = await asyncio.to_thread(self._view, new)
            if asked and self.session.deps.recall is not None and (before := await self.session.deps.recall(asked, 4)):
                view = f"earlier: {json.dumps(before, ensure_ascii=False)[:3000]}\n{view}"
            began = time.monotonic()
            answer = parsed(await self.ask("support", LOOK + (ASKED if asked else ""), view, LOOK_TOKENS, WITHIN_S))
        except Exception as exc:  # noqa: BLE001
            tally["failed"] += 1
            log.warning("session %s support: nobody could look: %s", self.session.id, exc)
            if asked:
                await self.show({"kind": "note", "title": "답하지 못했어요", "text": "지금은 언어 모델에 닿지 않아요. 말씀은 기록해 두었어요."})
            return
        sure, situation, card = answer.get("sure"), str(answer.get("situation") or ""), answer.get("card")
        sure = float(sure) if isinstance(sure, (int, float)) else 0.0
        found = "an answer that cannot be read" if not answer else f"card of kind {kind_named(card)}" if isinstance(card, dict) else "no card"
        log.info("session %s support: looked at %d new line(s)%s in %.1f s: %s (situation %s %.2f)%s", self.session.id, len(new), ", one of them for her" if asked else "",
                 time.monotonic() - began, found, situation if situation in SITUATIONS else "unknown", sure, "" if self.on else "; nothing comes of it, the mode is off")
        if not self.on:
            return
        await self._guessed(situation, sure)
        if asked:
            await self.show(self._shaped(card if isinstance(card, dict) else {"kind": "unclear"}, asked), asked=True)
        elif isinstance(card, dict):
            if why := self._held_back(card):
                log.info("session %s support: card of kind %s held back: %s", self.session.id, kind_named(card), why)
            else:
                await self.show(self._shaped(card, ""))

    def _view(self, new: list[str]) -> str:
        """What the model gets to see."""
        lines = [f"({text})" if kind == "song" else text for _, kind, text in list(self._lines)[-CONTEXT_LINES - len(new):]]
        sound = ", ".join(f"{name} {share:.1f}" for name, share in sorted(self.sounds.items(), key=lambda s: -s[1]) if share >= 0.2)
        now = self.now()
        shown = [term for term, at in self._shown.items() if now - at < AGAIN_S]
        about = "" if self.session.deps.memory is None else self.session.deps.memory.card_context(500, topics=False)
        self._habits = growth.habits(self.store.outcomes(now - growth.LOOK_BACK_S))
        return "\n".join((*filter(None, (
            f"About him: {about}" if about else "", f"His own hint about this occasion: {self.hint}" if self.hint else "",
            f"So far taken for: {self.situation}" if self.situation else "", f"The place sounds like: {sound}" if sound else "",
            "A song plays on his phone." if self.session.music_playing else "", growth.told(self._habits), f"shown: {', '.join(shown[-30:])}" if shown else "")),
            "", "BEFORE:", *(line for line in lines if line not in new), "", "NEW:", *new))

    def _held_back(self, card: dict) -> str:
        """Why a card that nobody has asked for may not come now; "" when it may."""
        now, kind, term = self.now(), str(card.get("kind") or ""), phrases.normalize(str(card.get("term") or card.get("title") or ""))
        if kind not in ("answer", "term", "person", "thing", "number", "point", "song") or not term:
            return "it has no kind or no name that a card can have"
        if now - self._shown.get(term, -AGAIN_S) < AGAIN_S:
            return "it was explained a short while ago"
        if self.session.music_playing and not self.session.lyrics_now() and self.sounds.get("speech", 0.0) <= self.sounds.get("singing", 0.0):
            return "nobody can tell whether these are words of somebody or of the song"
        if kind == "point" and self.situation != "meeting":
            return "a decision is noted in a meeting alone"
        if now - self._card_at < (min(POINT_S, BETWEEN_S) if kind == "point" else BETWEEN_S):
            return "the last card came a moment ago"
        if self._habits.get(kind) == "less" and now - self._kinds_at.get(kind, -SELDOM_S) < SELDOM_S:
            return "he mostly puts this kind away, so it comes seldom"
        return ""

    @staticmethod
    def _shaped(card: dict, asked: str) -> dict:
        kind = str(card.get("kind") or "answer")
        if kind not in MODEL_KINDS:
            kind = "answer"
        if kind == "order":
            order = phrases.without_call(asked).strip()
            return {"kind": "order", "title": "대화 지원 중이에요", "text": "지금은 소리 없이 카드로만 답해요. 끄고 바로 해 드릴까요?",
                    "buttons": [{"label": "끄고 하기", "do": "off", "value": order}]}
        if kind == "unclear":
            return {"kind": "answer", "title": "무엇을 말하는지 못 들었어요", "text": "이름을 넣어서 한 번 더 물어봐 주세요."}
        words = {key: " ".join(str(card.get(key) or "").split()) for key in ("term", "title", "text", "ask", "query")}
        sum_ = card.get("sum") if isinstance(card.get("sum"), dict) else {}
        sum_ = {key: str(sum_.get(key) or "").strip()[:120] for key in ("expr", "unit")} if kind != "point" and sum_.get("expr") else None
        wiki = card.get("wiki") if isinstance(card.get("wiki"), dict) else {}
        wiki = {lang: title for lang in ("ko", "en") if (title := " ".join(str(wiki.get(lang) or "").split())[:80])}
        return {"kind": kind, "term": words["term"][:60], "title": (words["title"] or words["term"])[:40], "text": words["text"][:160], "ask": (words["ask"] or asked or words["term"])[:300],
                "sum": sum_, "search": kind != "point" and not sum_ and (card.get("search") is not False or (not words["text"] if asked else kind in LOOKED_UP)), "query": words["query"][:120], "wiki": wiki,
                "see": {"en": wiki.get("en", ""), "ko": wiki.get("ko") or words["term"][:60]} if card.get("see") is True else None}

    async def show(self, card: dict, asked: bool = False) -> str:
        """Lays a card on his screen and keeps it in the record. What it still lacks (facts, pictures, its form) the stage finds."""
        now = self.now()
        card = {"id": uuid.uuid4().hex[:12], "at": now, "asked": asked, "situation": self.situation, **card}
        if card["kind"] not in ("situation", "note", "order", "summary"):
            self._shown[phrases.normalize(str(card.get("term") or card["title"]))] = now
            if card["kind"] not in ("point", "scripture", "hymn"):
                self._named.append(str(card.get("term") or card["title"]))
            if not asked:
                self._card_at = self._kinds_at[card["kind"]] = now
            if self.record:
                await asyncio.to_thread(self.store.card, self.record, card)
        said = [text for _, kind, text in list(self._lines)[-6:] if kind != "song"]
        self.stage.card(self.session.device, {**card, "said": said, "location": self.session.location})
        self._tally["cards"] += 1
        log.info("session %s card %s %s%s", self.session.id, card["kind"], card["id"], " (asked for)" if asked else "")
        return card["id"]

    async def tell(self, text: str) -> None:
        """What she would have said aloud."""
        await self.show({"kind": "note", "title": "벨로디", "text": " ".join(phrases.spoken(text).split())[:600]})

    async def _announced(self, text: str) -> None:
        """A passage or a hymn that is announced is there before the page is turned."""
        for passage in scripture.passages(text)[:2]:
            if self._anew(passage.name):
                verses = await asyncio.to_thread(scripture.verses, passage)
                await self.show({"kind": "scripture", "term": passage.name, "title": passage.name, "text": "\n".join(f"{n} {words}" for n, words in verses), "source": scripture.FROM}, asked=True)
        if (n := scripture.hymn(text, self.situation == "worship")) is not None and self._anew(f"찬송가 {n}장"):
            await self.show({"kind": "hymn", "term": f"찬송가 {n}장", "title": f"찬송가 {n}장", "text": "", "hymn": n}, asked=True)

    def _anew(self, name: str) -> bool:
        return self.now() - self._shown.get(phrases.normalize(name), -ANNOUNCED_S) > ANNOUNCED_S

    # -------------------------------------------------------------- the notes

    async def _finish(self, record: str | None) -> dict | None:
        return await self._sum(record) if record and await asyncio.to_thread(self.store.end, record) else None

    async def _show_notes(self, record: str, notes: dict) -> None:
        await self.show({"kind": "summary", "title": notes["title"], "text": "\n".join([notes["overview"], *(f"· {point}" for point in notes["points"][:5])]), "record": record,
                         "buttons": [{"label": "기록 보기", "do": "open", "value": record}]}, asked=True)

    async def sum_up(self) -> None:
        """He wants to know what has been said so far."""
        record = self.record
        if record and (notes := await self._sum(record)):
            await self._show_notes(record, notes)
        else:
            await self.show({"kind": "note", "title": "아직 요약할 말이 없어요", "text": ""})

    async def _sum(self, record: str) -> dict | None:
        lines = [line for line in await asyncio.to_thread(self.store.lines, record) if line["kind"] != "song"]
        if sum(len(line["text"]) for line in lines) < WORTH_CHARS:
            log.info("session %s support: no summary of record %s: too little was said", self.session.id, record)
            return None
        head = await asyncio.to_thread(self.store.record, record)
        about = f"Occasion: {SITUATIONS.get(head['situation'], 'unknown')}. {head['hint']}\n\n"
        try:
            notes = await self._minutes(about, [f"[{clock(line['at'])}] {line['text']}" for line in lines])
        except Exception as exc:  # noqa: BLE001 - the words are there all the same, and he may ask again
            log.warning("session %s support: no summary of %s: %s", self.session.id, record, exc)
            return None
        await asyncio.to_thread(self.store.summarise, record, notes["title"], notes, lines[-1]["id"])
        log.info("session %s support: summary of record %s written (%d points)", self.session.id, record, len(notes["points"]))
        self.tell_stage()
        return notes

    async def _minutes(self, about: str, lines: list[str], room: int = 40000, system: str = NOTES, points: int = 7) -> dict:
        parts, size = [[]], 0
        for line in lines:
            if size + len(line) > room:
                parts.append([])
                size = 0
            parts[-1].append(line)
            size += len(line) + 1
        said = [notes_of(parsed(await self.ask("notes", system, about + "\n".join(part), 2400, 90.0)), points) for part in parts]
        if len(said) == 1:
            return said[0]
        whole = "\n\n".join(f"Part {n}:\n{json.dumps(part, ensure_ascii=False)}" for n, part in enumerate(said, 1))
        return notes_of(parsed(await self.ask("notes", system + "\nWhat you get now are the minutes of the parts, in their order. Make one out of them.", about + whole, 2400, 90.0)), points)

    # ---------------------------------------------------------------- the day

    async def sum_day(self, since: float) -> None:
        """He wants to know what happened on the day that begins at ``since``: written from the minutes of its records, and from the words of those that have none that
        holds all of them. It is kept, and written again only when more has been said."""
        if since in self._days:
            return  # it is being written
        self._days.add(since)
        try:
            day = await asyncio.to_thread(self.store.day, self.session.device, since)
            if not day["stale"]:
                return
            said, records, upto = [], [], 0
            for head in day["records"]:
                lines = [line for line in await asyncio.to_thread(self.store.lines, head["id"]) if line["kind"] != "song"]
                if not lines:
                    continue
                records.append(head["id"])
                upto = max(upto, lines[-1]["id"])
                said.append(f"[{clock(head['began'])}~{clock(head['last'])}] {SITUATIONS.get(head['situation'], '')}".rstrip())
                if (notes := head["summary"]) and head["summed"] == lines[-1]["id"]:
                    said += [notes["overview"], *(f"- {point}" for point in notes["points"]), *(f"- 할 일: {next_}" for next_ in notes["next"])]
                else:
                    said += [f"[{clock(line['at'])}] {line['text']}" for line in lines]
            try:
                notes = await self._minutes(f"The day: {time.strftime('%Y-%m-%d', time.localtime(since + DAY_S / 2))}\n\n", said, system=DAY, points=12)
            except Exception as exc:  # noqa: BLE001 - the words are there all the same, and he may ask again
                log.warning("session %s support: no account of a day: %s", self.session.id, exc)
                return
            if await asyncio.to_thread(self.store.keep_day, self.session.device, since, upto, notes, records):
                log.info("session %s support: account of a day written (%d records, %d points)", self.session.id, len(records), len(notes["points"]))
        finally:
            self._days.discard(since)


def clock(at: float) -> str:
    return time.strftime("%H:%M", time.localtime(at))


def kind_named(card: dict) -> str:
    """The kind of the model's card, for the log: one that it has made up may be a word that was said."""
    kind = card.get("kind")
    return kind if kind in MODEL_KINDS else "unknown"


def notes_of(raw: dict, points: int = 7) -> dict:
    """The minutes in their one shape; without an overview they are none."""
    def words(value: Any) -> str:
        return " ".join(str(value or "").split())

    def several(value: Any, most: int) -> list[str]:
        return [said for item in value if (said := words(item))][:most] if isinstance(value, list) else []

    if not (overview := words(raw.get("overview"))):
        raise ValueError("no minutes in the answer")
    details = [{"topic": words(item.get("topic")), "text": words(item.get("text"))} for item in raw.get("details") or [] if isinstance(item, dict) and words(item.get("text"))][:8]
    return {"title": words(raw.get("title"))[:40] or overview[:24], "overview": overview, "points": several(raw.get("points"), points), "details": details, "next": several(raw.get("next"), 10)}
