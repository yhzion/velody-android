"""Lyrics that come late, or are of another song. 2026-12-23: "늦게라도 나와야 하는데, 가사가 전혀 나오지 않았어." """
import asyncio
import contextlib
import json
import logging
import tempfile
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest

import director
import music
import performance
import songs

LENGTH = 60
BEATS = {"tempo": 120, "beats": [0.0], "downbeats": [0], "downbeatPhase": 0, "sections": [0.0], "duration": float(LENGTH), "fps": 1,
         **{k: [0.5] * LENGTH for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}
WORDS = ["지나간 줄", "지금 줄", "다음 줄", "마지막 줄"]
TIMES = [5, 19, 27, 40]
SYNCED = [{"t_ms": t * 1000, "text": text} for t, text in zip(TIMES, WORDS)]
PLAIN = [{"text": text} for text in WORDS]
WRONG = [{"t_ms": t * 1000, "text": f"남의 노래 {t}"} for t in TIMES]


class Ear:
    """Finds the words of WORDS, and no others. While `deaf` is set it listens without an end."""

    def __init__(self):
        self.asked: list[list[str]] = []
        self.free = asyncio.Event()
        self.free.set()

    async def hear(self, audio, lines, partial=False, transcribe=True):
        self.asked.append([line["text"] for line in lines or []])
        await self.free.wait()
        yield {"beats": BEATS}
        sung = [line["text"] for line in lines or []] == WORDS
        yield {"lines": [{"n": n, "t": float(t), "end": t + 3.0, "text": text, "chars": [t + 0.1 * i for i in range(len(text.replace(" ", "")))]}
                         for n, (t, text) in enumerate(zip(TIMES, WORDS))] if sung else [], "match": 0.5 if sung else 0.15, "took": 1.0}


class Page:
    def __init__(self):
        self.got: list[dict] = []
        self.transport = mock.Mock()

    async def send(self, text: str) -> None:
        self.got.append(json.loads(text))

    def lines(self) -> list[str]:
        """The words that were put on the screen, in order."""
        cues = [m["xml"] for m in self.got if m["type"] == "cue" and ' line="' in m["xml"]]
        return [next(text for text in [*WORDS, *(w["text"] for w in WRONG)] if text in cue) for cue in cues]

    def known(self) -> list[str]:
        """The lines of the song as the page has them last."""
        told = [m["value"]["lyrics"] for m in self.got if m["type"] == "data"]
        return [line["text"] for line in told[-1]] if told else []


async def hands(self, name, prompt, rank, model):
    """The models: a curtain, no storyboard, and every line in plain words."""
    self.prompts = [*getattr(self, "prompts", []), (name, prompt)]
    if name == "curtain":
        yield '<cue op="scene" idea="밤" ink="#ffffff" palette="#000000"><style>.v1{color:#fff}</style></cue>'
    elif name[0] == "l" and name[1:].isdigit():
        yield f'<cue split="words"><p class="v1">{self.text[int(name[1:])]}</p></cue>'


async def settle(rounds: int = 60) -> None:
    for _ in range(rounds):
        await asyncio.sleep(0.002)


class LateCase(StageTest):
    def setUp(self) -> None:
        super().setUp()
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.others = mock.Mock(return_value=[])
        for patch in (mock.patch.object(songs, "HEARD", Path(temp.name) / "heard"), mock.patch.object(performance, "PAST", Path(temp.name) / "past.json"),
                      mock.patch.object(performance.Performance, "_read", hands), mock.patch.object(performance, "system_text", lambda: ""),
                      mock.patch.object(music, "other_lyrics", self.others), mock.patch.object(director, "screen_model", lambda: "test/model"),
                      mock.patch.object(director.Session, "record", lambda *a: None), mock.patch.dict(performance._known, clear=True)):
            patch.start()
            self.addCleanup(patch.stop)

    def track(self, name: str = "song", **more) -> dict:
        return {"id": name, "title": name, "artist": "가수", "duration_ms": LENGTH * 1000, "path": f"/tmp/{name}.m4a", "url": f"/{name}.m4a", "lyrics": [],
                "video": {"title": name, "channel": "가수"}, **more}

    def play(self, story) -> None:
        async def run():
            self.ear = Ear()
            with mock.patch.object(songs, "ear", self.ear):
                session, page = director.Session("fold"), Page()
                session.pages, session.hello = [page], {"w": 475, "h": 751}
                try:
                    await asyncio.wait_for(story(session, page), 10)
                finally:
                    for p in list(performance._known.values()):
                        performance._forget(p)
                    session.leave()
                    await settle(3)
        asyncio.run(run())

    def late(self, name: str = "song", lyrics=SYNCED) -> None:
        performance.late_lyrics(self.track(name, lyrics=lyrics))


class LateLyricsTest(LateCase):
    def test_they_are_shown_from_the_present_position_on(self) -> None:
        for lyrics in (SYNCED, PLAIN):
            async def story(session, page):
                session.perform(self.track(lyrics_late=True))
                await settle()
                performance.clock(session, {"id": "song", "t": 20.0, "playing": True})
                await settle()
                self.assertEqual((page.lines(), page.known()), ([], []))
                self.others.assert_not_called()  # they are still to come
                self.late(lyrics=lyrics)
                await settle()
                self.assertEqual(page.known(), WORDS)
                self.assertEqual(set(page.lines()), {"지금 줄", "다음 줄", "마지막 줄"}, "what is past is skipped")
                p = performance._known["song"]
                self.assertEqual([("지금 줄" in prompt) for name, prompt in p.prompts if name == "shots"], [False, True], "directed again, with the words")

            with self.subTest(lyrics=lyrics):
                self.play(story)

    def test_lines_with_times_do_not_wait_for_the_ear(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            await settle()
            performance.clock(session, {"id": "song", "t": 19.5, "playing": True})
            self.ear.free.clear()
            self.late()
            await settle()
            self.assertEqual((page.known(), page.lines()), (WORDS, ["지금 줄"]))
            self.ear.free.set()
            await settle()
            self.assertEqual(page.lines()[0], "지금 줄")
            self.assertIn("다음 줄", page.lines())
        self.play(story)

    def test_a_song_that_is_only_prepared_begins_with_them(self) -> None:
        async def story(session, page):
            session.spawn(performance.prepare(session.hello, self.track(lyrics_late=True), "test/model"))
            await settle()
            self.late()
            await settle()
            session.perform(self.track(lyrics=SYNCED))
            await settle()
            self.assertEqual(next(m for m in page.got if m["type"] == "data")["value"]["lyrics"][0]["text"], WORDS[0])
            self.assertEqual(page.lines()[0], WORDS[0])
        self.play(story)

    def test_they_may_come_in_the_same_breath_as_the_song(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            asyncio.get_running_loop().call_soon(self.late)  # as the director does it
            await settle()
            self.assertEqual(page.known(), WORDS)
        self.play(story)

    def test_a_page_that_comes_even_later_gets_them_too(self) -> None:
        async def story(session, page):
            session.pages = []
            session.perform(self.track(lyrics_late=True))
            await settle()
            performance.clock(session, {"id": "song", "t": 20.0, "playing": True})
            self.late()
            await settle()
            session.pages = [page]
            await session.arrive(page, {**session.hello, "have": {}})
            self.assertEqual(page.known(), WORDS)
            self.assertIn("지금 줄", page.lines())
        self.play(story)

    def test_after_a_stop_nothing_comes(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            await settle()
            await session.clear()
            before = len(page.got)
            self.late()
            await settle()
            self.assertEqual(page.got[before:], [])
        self.play(story)

    def test_another_song_is_left_alone(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            await settle()
            session.perform(self.track("second"))
            await settle()
            performance.clock(session, {"id": "second", "t": 20.0, "playing": True})
            self.late()
            await settle()
            self.assertEqual((page.known(), page.lines()), ([], []))
        self.play(story)

    def test_when_the_late_answer_is_that_there_are_none_others_are_looked_for(self) -> None:
        self.others.return_value = [PLAIN]

        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            await settle()
            self.late(lyrics=[])
            await asyncio.sleep(0.05)
            await settle()
            self.assertEqual(page.known(), WORDS)
        self.play(story)


class WrongLyricsTest(LateCase):
    """2026-12-23: 42 lines of another song were found and dropped, match 0.15, and nothing else was tried."""

    def hear(self, track: dict) -> tuple[list[dict], list[str]]:
        async def run():
            ear = Ear()
            with mock.patch.object(songs, "ear", ear):
                return [part async for part in songs.hear(track)], ear.asked
        return asyncio.run(run())

    def test_another_source_is_held_against_the_voice(self) -> None:
        self.others.return_value = [[{"text": "auch falsch"}], PLAIN]
        parts, asked = self.hear(self.track(lyrics=WRONG))
        self.assertEqual(parts[1], {"lyrics": []}, "the wrong ones are taken back before others are looked for")
        self.assertEqual((parts[-1]["lyrics"], [line["text"] for line in parts[-1]["lines"]]), (PLAIN, WORDS))
        self.assertEqual(asked, [[w["text"] for w in WRONG], ["auch falsch"], WORDS])
        again, asked = self.hear(self.track(lyrics=WRONG))
        self.assertEqual((again[-1]["lyrics"], asked, self.others.call_count), (PLAIN, [], 1), "the next time they are there at once")

    def test_words_that_nobody_sings_never_stay(self) -> None:
        self.others.return_value = [[{"text": "auch falsch"}]]
        parts, _ = self.hear(self.track(lyrics=WRONG))
        self.assertEqual((parts[-1]["lines"], "lyrics" in parts[-1]), ([], False))

    def test_the_stage_changes_to_the_right_words(self) -> None:
        self.others.return_value = [PLAIN]

        async def story(session, page):
            self.ear.free.clear()
            session.perform(self.track(lyrics=WRONG))
            await settle()
            performance.clock(session, {"id": "song", "t": 19.5, "playing": True})
            await settle()
            self.assertEqual(page.known(), [w["text"] for w in WRONG])
            self.ear.free.set()
            await asyncio.sleep(0.05)
            await settle()
            self.assertEqual(page.known(), WORDS)
            self.assertEqual(page.lines()[-3:], ["지금 줄", "다음 줄", "마지막 줄"])
            self.assertFalse(performance._known["song"].task.done())
        self.play(story)

    def test_one_line_says_why_there_are_none(self) -> None:
        logging.disable(logging.NOTSET)
        broken = mock.Mock(hear=mock.Mock(side_effect=OSError("no room")))
        for lyrics, ear, why in (([], None, "none were found"), (WRONG, None, "the voice sings none of the 1 that were found, match 0.15"),
                                 (PLAIN, broken, "the ear cannot be asked")):
            with self.subTest(why=why), self.assertLogs("songs", "INFO") as told, contextlib.ExitStack() as stack:
                if ear:
                    stack.enter_context(mock.patch.object(songs, "_hear", self.unheard))
                self.hear(self.track(lyrics=lyrics))
            self.assertEqual([why in line for line in told.output if "no lyrics for song" in line], [True])

    @staticmethod
    async def unheard(track, words):
        yield songs.unheard(track, songs._known(words))
