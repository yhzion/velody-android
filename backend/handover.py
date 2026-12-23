"""A request handed over while the boss may still go on with his sentence (#88).

He is answered from the first transcript on, and a pause in the middle of a sentence looks like its end. Until the merge
window has passed without another word of his (``sentence_over``), a request may be thought about, may read what it needs
(the weather, his tabs, songs) and may be answered aloud, but it touches nothing: no action, nothing on the screen, no answer
to a question, no goodbye. So it can be taken back at any moment, an action never runs twice, and none runs on half a
sentence. What does not wait can be undone: Haru's mute, "thinking" on the phone, the caption and the line in the conversation.

    a cough, or "어", "음"          -> he may still be thinking: the window begins again, twice at most
    he goes on, nothing said yet    -> taken back; both halves are handed over as one request
    he goes on, she has begun       -> what was said stands, the rest is taken back; his further words are handed over
                                       with the request they follow: what he had said, and what he heard of the answer
    he says "그만" after a request  -> taken back, and he is told so. After half a request it belongs to the sentence
    he says good night after it    -> the request stands; she says good night when it is done
    he leaves                      -> taken back, with whatever of it has not been recognised yet
    the window passes               -> ``settle``: everything that waited is done, once

A ``Sentence`` owns all that is kept of what he is saying: the sound, the words, the request. It ends with the window, or when
he takes it back, and what is recognised afterwards belongs to nobody. So no sound of his is acted on twice.
"""

from __future__ import annotations

import asyncio
import logging
from contextvars import ContextVar
from dataclasses import dataclass, field
from typing import Any

import phrases

log = logging.getLogger("velody.handover")

_current: ContextVar[Handed | None] = ContextVar("handed", default=None)


class Said(str):
    """Something Velody says, as it stands in the conversation from its first sound on, and how much of it he has heard."""

    before = ""  # the pieces he has heard to their end
    piece = ""  # the one being played
    share = 0.0  # how much of that one

    @property
    def heard(self) -> str:
        return f"{self.before} {phrases.so_far(self.piece, self.share)}".strip()

    @property
    def given(self) -> bool:
        return self.before == self

    def give(self) -> Said:
        self.before, self.piece = str(self), ""
        return self


@dataclass(eq=False)
class Stretch:
    """Sound that is recognised as one, and the words found in it. A longer one takes the place of its beginning."""

    frames: list[Any]
    skip: int = 0  # so many of them are done with
    read: int = 0  # so many of them have been recognised
    text: str = ""


@dataclass(eq=False)
class Sentence:
    """What he is saying, from its first sound until he cannot go on with it any more."""

    heard_at: float = 0.0  # when the last words of it were recognised
    quick: bool = False  # its end is looked for sooner, and its pieces are recognised together
    began: float = 0.0  # when he started to say its first words
    over_sound: bool = False  # music or a video played meanwhile
    stretches: list[Stretch] = field(default_factory=list)
    current: Stretch | None = None  # the one his next piece belongs to
    waited: int = 0  # how often a sound without words has made the wait for more of it begin again
    fresh: bool = False  # it has words that have not been handed over
    stopped: bool = False  # ... and they stop what was handed over before
    reply: str = ""  # what he is told about it, unless he goes on
    stop_word: Stretch | None = None
    farewell: Stretch | None = None  # good night, said after a request
    handed: Handed | None = None  # the request made of it
    settled: bool = False

    @property
    def text(self) -> str:
        """What he has said since she began to answer, or since he stopped her; without a farewell after it."""
        return " ".join(stretch.text for stretch in self.stretches if stretch.text and stretch is not self.farewell)

    @property
    def open(self) -> bool:
        """Whether words of his are in it: a sound may belong to them."""
        return self.handed is not None or bool(self.text)

    def answered(self) -> None:
        """She begins to answer what he has said so far; what he adds is a request of its own."""
        if self.current is not None:
            self.current.skip, self.current.text = self.current.read, ""
        self.stretches = [self.current] if self.current is not None else []

    def _cut(self, stretch: Stretch, size: int, *said: Stretch) -> None:
        """The first ``size`` frames of ``stretch``, and all before them, are ``said``."""
        later = self.stretches[self.stretches.index(stretch):]
        stretch.skip, stretch.text = size, ""
        self.stretches = [*said, *later]

    def stop(self, stretch: Stretch, size: int, words: str, reply: str) -> None:
        """``words``, the last thing he said, stop all that he has said before."""
        self.stop_word = Stretch([], text=words)
        self._cut(stretch, size, self.stop_word)
        self.stopped, self.reply = True, reply

    def closes(self, stretch: Stretch, size: int, before: str, words: str) -> None:
        """``words``, the last thing he said, are a farewell; what he said ``before`` stands."""
        self.farewell = Stretch([], text=words)
        self._cut(stretch, size, Stretch([], text=before), self.farewell)


@dataclass(eq=False)
class Handed:
    """One request, from the moment it is handed over. Everything done for it runs in its context (``enter``)."""

    text: str  # as it was recognised
    began: float  # when he started to say it
    over_sound: bool = False  # music or a video played meanwhile
    sentence: Sentence = field(default_factory=Sentence)
    follows: Handed | None = None  # the request he goes on with, when she had begun to answer it
    words: str = ""  # ``text`` with the known corrections
    said: list[Said] = field(default_factory=list)  # what was spoken for it before the window had passed
    undone: bool = False  # taken back before everything asked for in it had been answered
    reply: str = ""  # it only stops another one, and this is what he is told
    seq: int | None = None  # its caption on the phone
    line: tuple[str, str] | None = None  # its line in the transcript
    whole: asyncio.Future = field(default_factory=lambda: asyncio.get_running_loop().create_future())
    _tasks: set[asyncio.Task] = field(default_factory=set)

    def enter(self) -> None:
        """The current task works for this request from here on, and so does whatever it starts."""
        if self.whole.cancelled():
            raise asyncio.CancelledError
        _current.set(self)
        self._tasks.add(asyncio.current_task())

    @property
    def all_words(self) -> str:
        """All he has said, from the request it follows on."""
        return f"{self.follows.all_words} {self.words}" if self.follows is not None else self.words

    @property
    def answers(self) -> list[Said]:
        return [*(self.follows.answers if self.follows is not None else ()), *self.said]

    def speaks(self, text: Said) -> None:
        """``text`` is about to be heard for it. What answers half a sentence is not said any more once he has gone on."""
        if self.whole.cancelled():
            raise asyncio.CancelledError
        if not self.whole.done():
            self.said.append(text)

    def settle(self) -> None:
        if self.whole.done():
            return
        if self.sentence.settled:  # a second net: whatever goes wrong before, one sentence of his is acted on once
            log.error("a sentence was to be acted on a second time: %r", self.text[:80])
            return self.withdraw()
        self.sentence.settled = True
        self.whole.set_result(None)

    def withdraw(self) -> None:
        if self.whole.cancel():
            for task in self._tasks:
                task.cancel()

    def goes_on(self, text: str, over_sound: bool) -> Handed:
        """The sentence is ``text`` now, or, when she has begun to answer this request, he has said ``text`` as well. Takes this
        request back and returns the one that replaces it. It is as old as his first words, and what played over them makes it unsure."""
        self.withdraw()
        over, follows, seq = self.over_sound or over_sound, self if self.said else self.follows, None if self.said else self.seq
        return Handed(text, self.began, over, self.sentence, follows, seq=seq)

    async def gone(self) -> None:
        """Returns once nothing works for it any more."""
        if self._tasks:
            await asyncio.wait(self._tasks)


def current() -> Handed | None:
    """The request the current task works for; None for one that did not come through the microphone."""
    return _current.get()


def is_over() -> bool:
    """Whether nothing of what he said is to be waited for."""
    handed = _current.get()
    return handed is None or handed.whole.done() and not handed.whole.cancelled()


def withdrawn() -> bool:
    handed = _current.get()
    return handed is not None and handed.whole.cancelled()


async def sentence_over() -> None:
    """Returns once what he said is known to be his whole sentence. Raises CancelledError when he goes on with it."""
    handed = _current.get()
    if handed is not None:
        await asyncio.shield(handed.whole)
