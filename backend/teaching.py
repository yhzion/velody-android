"""Her voice in a lesson. The stage has prepared and checked it (``stage/lesson.py``); here its sentences are spoken one after another,
and the stage is told when each of them sounds, so that the board moves with the voice."""

from __future__ import annotations

import asyncio
import logging
import time

import numpy as np

import phrases

log = logging.getLogger("velody.teaching")
PREPARE_S = 360.0  # longer than this he waits for no lesson: written, read, mended and read again, with one line lost on the way
WORD_S = 40.0  # while it is prepared she says at most this often how far it is
CALM_S = 10.0  # ... and not so soon after words of his
BEGIN_S = 3.0  # how long the voice waits for the board
SETTLES_S = 0.6  # from the board's going up to the first word
BUSY = "그동안 계속 말씀하셔도 되고, 다른 일을 하셔도 돼요."
LASTS = "몇 분쯤 걸려요."  # measured on 2026-12-23: 65 to 279 s
FAILED = "지금은 설명을 준비할 수 없어요. 짧은 답이라도 필요하시면 말씀해 주세요."
READY = "{title}, 설명이 준비됐어요. 지금 시작할까요?"
START = {"label": "지금 시작", "answer": "지금 시작해 줘"}
LATER = {"label": "나중에", "answer": "나중에 할게"}
HEARD_AFTER_S = 0.2  # from the first frame of a clip until the phone sounds it: its audio track fills up first, then its mixer and loudspeaker. Not measured
ANSWER_S = 14.0  # how long she waits for his answer
SAYS_S = 0.16  # about as long as she takes for a character, when nobody can tell
RATE = 24_000
VOICED = 0.012


def onset(audio: np.ndarray) -> tuple[float, float]:
    """When the voice in a clip begins and ends, in seconds."""
    loud = np.flatnonzero(np.abs(audio) > VOICED)
    return (loud[0] / RATE, loud[-1] / RATE) if len(loud) else (0.0, len(audio) / RATE)


class Teaching:
    """One lesson on one phone. He can stop it, go on, and go back and forth in it."""

    def __init__(self, actions, session):
        self.actions, self.session, self.stage = actions, session, actions.stage
        self.moment = ""
        self.ask = ""
        self.title = self.key = ""  # when it is ready
        self.words = session.context.get("words", 0)  # how much he had said when he asked for it
        self.watched = True  # the page can be seen
        self.news: asyncio.Queue[dict] = asyncio.Queue()  # guard: no-bound: a few words of the page for each step; it goes with the lesson
        self.steps: list[dict] = []
        self.at = 0  # the step that comes next
        self.steered = False  # he has touched a button while she was speaking
        self.playing = False
        self.preparing = False

    # -- before it

    async def prepare(self, ask: str, wait: str, kept: str = "", before: str = "") -> str | None:
        """Has the lesson made, or fetched when it is ``kept``. "" when it is ready, what she has to say instead when there is none, None when nobody could make it."""
        began = told = time.monotonic()
        self.ask, self.preparing = ask, True
        self.moment = self.stage.teach(self.session.device, ask, wait, self.actions.location(self.session), kept, before)
        stage, said = "", {""}
        try:
            async with asyncio.timeout(PREPARE_S):
                while True:
                    try:
                        news = await asyncio.wait_for(self.news.get(), 1.0)
                    except TimeoutError:
                        if not self.stage.connected:
                            return None  # it has gone, and the lesson with it
                        if stage not in said and time.monotonic() - max(told, self.session.context.get("words_at", 0.0) + CALM_S - WORD_S) > WORD_S and self._calm():
                            told = time.monotonic()
                            said.add(stage)
                            self.actions.spawn(self.actions.phone(self.session).report(stage))
                        continue
                    stage = news.get("say", stage)
                    if "steps" in news:
                        self.steps, self.key, self.title = news["steps"], news.get("key", ""), news.get("title", "")
                        self.watched = news.get("watched", True)
                        return ""
                    if "cannot" in news:
                        return news["cannot"]
                    if "failed" in news or "gone" in news:
                        return None
        except TimeoutError:
            log.warning("no lesson on %r after %.0f s", ask[:60], PREPARE_S)
            return None
        finally:
            self.preparing = False
            log.info("lesson on %r: %d steps after %.1f s", ask[:60], len(self.steps), time.monotonic() - began)

    def _calm(self) -> bool:
        """Whether a word of hers would interrupt nothing: no talk, no song, no question."""
        phone, context = self.actions.phone(self.session), self.session.context
        return not (phone.closed or phone.vad.active or phone.music_playing or phone.question or context.get("working") or self.actions.floor(phone).locked())

    def expected(self) -> bool:
        """Whether he has done nothing but wait for it."""
        return self.watched and self._calm() and self.session.context.get("words", 0) == self.words

    async def run(self, ask: str, wait: str, before: str = "") -> None:
        """Prepares it beside the talk. It begins by itself when he has only waited; otherwise it waits for his word or a touch."""
        instead = await self.prepare(ask, wait, before=before)
        if instead is None or instead:
            await self.actions.tell(self.session, instead or FAILED)
            return
        self.actions.keep_lesson(self)
        if self.expected():
            await self.begin()
        else:
            await self.actions.offer_lesson(self, READY.format(title=self.title or self.ask))

    async def begin(self, _phone=None) -> None:
        """Gives it, from where it is; the conversation listens to it meanwhile without a word."""
        phone = self.actions.phone(self.session)
        phone.busy_actions += 1
        try:
            await phone.hold_haru()
            await self.play()
        finally:
            phone.busy_actions -= 1
            await phone.release_haru()

    def hears(self, message: dict) -> None:
        """What the stage sends about this lesson."""
        if message.get("type") == "steer":
            self.steer(str(message.get("do")))
        elif "dropped" in message and self.playing:  # something else has taken the screen
            self._cut(len(self.steps))
        else:
            self.news.put_nowait(message)

    # -- while it is given

    async def play(self) -> None:
        """Goes on with it until it is over, he stops it or speaks into it."""
        if self.playing:
            return
        self.playing = True
        session = self.actions.phone(self.session)
        try:
            async with self.actions.floor(session):
                self._warm()
                await self._board()
                while self.at < len(self.steps):
                    step = self.steps[self.at]
                    self.at += 1
                    self._warm()
                    self.steered = False
                    if not await self._say(step):
                        if self.steered:
                            continue
                        self.at -= 1  # he spoke into it: the step is told from its beginning when he comes back to it
                        break
                    if step.get("ask") and not await self._question(step):
                        break
        finally:
            self.playing = False
            self.stage.said(self.moment)

    async def _board(self) -> None:
        """Has the board put up. Without the stage the voice goes on alone."""
        self.stage.begin(self.moment)
        try:
            async with asyncio.timeout(BEGIN_S if self.stage.connected else 0):
                while "began" not in await self.news.get():
                    pass
            await asyncio.sleep(SETTLES_S)
        except TimeoutError:
            log.warning("no board for the lesson on %r", self.ask[:60])

    def steer(self, do: str) -> None:
        """He has touched one of the buttons below the board."""
        if do == "pause" and self.playing:
            self._cut(len(self.steps))
            return
        if do == "back":
            self._cut(max(0, self.at - (2 if self.playing else 1)))
        elif do == "next":
            self._cut(self.at)
        if not self.playing:
            self.actions.spawn(self.begin())

    def _cut(self, to: int) -> None:
        here, self.at, self.steered = self.at, to, True
        phone = self.actions.phone(self.session)
        if phone.question is not None:
            self.actions.spawn(phone.end_question(None))
        phone.stop_clip()
        if to == len(self.steps) and here < to:  # stopped: it goes on from here when he wants it to
            self.actions.spawn(self._stopped(max(0, here - 1)))

    async def _stopped(self, at: int) -> None:
        while self.playing:
            await asyncio.sleep(0.05)
        self.at = at

    def _warm(self) -> None:
        """The sentence after this one is synthesized meanwhile."""
        if self.at < len(self.steps):
            for piece in phrases.breaths(self.steps[self.at]["say"])[:2]:
                self.actions.spawn(self.actions.deps.synthesize(piece))

    async def _say(self, step: dict) -> bool:
        """Speaks one line; False when it was cut short. Where it cannot be synthesized the board moves all the same, and nobody else says it:
        Haru would put it in words that nobody has checked."""
        text, phone = step["say"], self.actions.phone(self.session)
        if phone.closed:
            return False
        try:
            await asyncio.gather(*map(self.actions.deps.synthesize, phrases.breaths(text)))
        except Exception as exc:
            log.warning("a step without voice: %s", exc)
            lasts = len(text) * SAYS_S
            self.stage.saying(self.moment, step["n"], 0, len(text), 0.0, lasts)
            until = time.monotonic() + lasts
            while time.monotonic() < until and not self.steered:
                await asyncio.sleep(0.05)
            return not self.steered
        heard = 0  # characters

        def sounds(piece: str, audio: np.ndarray, wait: float) -> None:
            nonlocal heard
            start = max(0, text.find(piece, heard))
            begins, ends = onset(audio)
            heard = start + len(piece)
            self.stage.saying(self.moment, step["n"], start, heard, wait + HEARD_AFTER_S + begins, ends - begins)
        phone.on_clip = sounds
        try:
            told = await phone.report(text, again=True)
        finally:
            phone.on_clip = None
        return told and phrases.normalize(phone.said) == phrases.normalize(text)

    async def _question(self, step: dict) -> bool:
        """Waits for his answer and takes it up. A wrong one gets a second try. False when he has done something else instead."""
        for tries in (1, 2):
            phone = self.actions.phone(self.session)
            text = phrases.sentences(step["say"])[-1]
            asked = time.monotonic()
            answer = await phone.ask(text, [{"label": choice, "answer": choice} for choice in step["ask"]], ttl_s=ANSWER_S)
            if self.steered:
                return True
            if answer is None and time.monotonic() - asked < ANSWER_S - 0.5:
                return False  # he has stopped it, or left
            if phone.closed:
                return False
            self.stage.answered(self.moment, step["n"], answer or "")
            try:
                async with asyncio.timeout(2.0):
                    while "heard" not in (news := await self.news.get()):
                        pass
            except TimeoutError:
                return True  # the stage is away: she goes on
            for line in news["steps"]:
                if not await self._say(line):
                    return self.steered
            if news["verdict"] == "right" or not answer:
                return True
        return True
