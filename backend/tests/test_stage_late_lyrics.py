"""Lyrics that come late, or are of another song. 2026-12-23: "늦게라도 나와야 하는데, 가사가 전혀 나오지 않았어." """
import asyncio
import json
import logging
import unittest
from unittest import mock

from test_stage_sandbox import StageTest

import director
import music
import performance
import songs
from cues import words
from waits import settled

LENGTH = 60
BEATS = {"tempo": 120, "beats": [0.0], "downbeats": [0], "downbeatPhase": 0, "sections": [0.0], "duration": float(LENGTH), "fps": 1,
         **{k: [0.5] * LENGTH for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}
WORDS = ["지나간 줄", "지금 줄", "다음 줄", "마지막 줄"]
TIMES = [5, 19, 27, 40]
SYNCED = [{"t_ms": t * 1000, "text": text} for t, text in zip(TIMES, WORDS)]
PLAIN = [{"text": text} for text in WORDS]
WRONG = [{"t_ms": t * 1000, "text": f"남의 노래 {t}"} for t in TIMES]


def checked(lines: list[dict], confirmed: bool = True) -> music.Lyrics:
    return music.Lyrics(lines, {"by": ["LRCLIB x2" if confirmed else "LRCLIB"], "agreement": 0.9 * confirmed, "confirmed": confirmed, "script": "Hangul"})


class Ear:
    """Finds the words of WORDS, and no others. It hears nothing until it is `free`."""

    def __init__(self):
        self.asked: list[list[str]] = []
        self.agreed: list[bool] = []
        self.settled: list[bool] = []  # of every ask: whether it was to place the words all the same
        self.free = asyncio.Event()
        self.free.set()

    async def hear(self, audio, lines, partial=False, transcribe=True, agreed=False, settle=False):
        self.asked.append([line["text"] for line in lines or []])
        self.settled.append(settle)
        self.agreed.append(agreed)
        await self.free.wait()
        yield {"beats": BEATS}
        sung = [line["text"] for line in lines or []] == WORDS
        yield {"lines": [{"n": n, "t": float(t), "end": t + 3.0, "text": text, "chars": [t + 0.1 * i for i in range(len(text.replace(" ", "")))]}
                         for n, (t, text) in enumerate(zip(TIMES, WORDS))] if sung else [], "match": 0.5 if sung else 0.15, "took": 1.0, **({"order": 1.6 if sung else 1.05, "fits": sung} if lines else {})}


class Doubt(Ear):
    """What the ear said of 체포하겠어 on 2026-12-26: WORDS fit 1.16 times better in their order than shuffled, whoever wrote them, which is short of
    the 1.20 one hand needs and over the 1.15 two hands need. Other words it refuses outright."""

    async def hear(self, audio, lines, partial=False, transcribe=True, agreed=False, settle=False):
        self.asked.append([line["text"] for line in lines or []])
        self.agreed.append(agreed)
        self.settled.append(settle)
        await self.free.wait()
        yield {"beats": BEATS}
        sung, mine = len(lines or []) == len(WORDS) and all(text.startswith(word) for text, word in zip((line["text"] for line in lines), WORDS)), bool(lines) and agreed
        yield {"lines": [{"n": n, "t": float(t), "end": t + 3.0, "text": text, "chars": [t + 0.1 * i for i in range(len(text.replace(" ", "")))]}
                         for n, (t, text) in enumerate(zip(TIMES, WORDS))] if sung and (mine or settle) else [],
               "match": 0.19 if sung else 0.15, "took": 1.0, **({"order": 1.16 if sung else 1.05, "fits": sung and mine} if lines else {})}


class Page:
    def __init__(self):
        self.got: list[dict] = []
        self.transport = mock.Mock()

    async def send(self, text: str) -> None:
        self.got.append(json.loads(text))

    def lines(self) -> list[str]:
        """The words that were put on the screen, in order."""
        said = [words(m["xml"]) for m in self.got if m["type"] == "cue" and ' line="' in m["xml"] and 'line="-1"' not in m["xml"]]
        return [text for cue in said for text in [*WORDS, *(w["text"] for w in WRONG)] if text == cue]

    def space(self) -> list[dict]:
        """The descriptions of the space that it got."""
        return [m["value"] for m in self.got if m["type"] == "data" and m["key"] == "space"]

    def known(self) -> list[str]:
        """The lines of the song as the page has them last."""
        told = [m["value"]["lyrics"] for m in self.got if m["type"] == "data" and m["key"] == "music"]
        return [line["text"] for line in told[-1]] if told else []


def silent(system, question, model, stop):
    """No model answers: the song is staged by rule."""
    raise OSError("no model in tests")


async def settle(rounds: int = 60) -> None:
    """Time enough for what has been set going. On a busy machine its threads take longer, and so does this."""
    for _ in range(rounds):
        await asyncio.sleep(0.002)
        await asyncio.to_thread(int)


async def until(there, seconds: float = 5) -> None:
    """Waits for what a busy machine may bring late; the assertion that follows says what is missing."""
    for _ in range(int(seconds / 0.002)):
        if there():
            return
        await asyncio.sleep(0.002)


class LateCase(StageTest):
    def setUp(self) -> None:
        super().setUp()
        self.others = mock.Mock(return_value=([], []))
        self.writer = mock.Mock(side_effect=silent)
        for patch in (mock.patch.object(performance.song_space, "write", self.writer), mock.patch.object(performance, "PAST", performance.deque(maxlen=6)),
                      mock.patch.object(music, "other_lyrics", self.others), mock.patch.object(director, "song_model", lambda: "test/model"),
                      mock.patch.object(director.Session, "record", lambda *a: None), mock.patch.dict(performance._known, clear=True)):
            patch.start()
            self.addCleanup(patch.stop)

    def track(self, name: str = "song", **more) -> dict:
        return {"id": name, "title": name, "artist": "가수", "duration_ms": LENGTH * 1000, "path": f"/tmp/{name}.m4a", "url": f"/{name}.m4a", "lyrics": [],
                "video": {"title": name, "channel": "가수"}, "lyrics_check": getattr(more.get("lyrics"), "check", None), **more}

    def play(self, story, ear: Ear | None = None) -> None:
        async def run():
            self.ear = ear or Ear()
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

    def late(self, name: str = "song", lyrics=SYNCED, confirmed: bool = True) -> None:
        performance.late_lyrics(self.track(name, lyrics=checked(lyrics, confirmed)))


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
                self.assertEqual(page.lines(), WORDS, "all of them, and each once: the page knows where it is in the song")
                asked = [call.args[1] for call in self.writer.call_args_list if call.args[0] == performance.song_space.JOURNEY]
                self.assertIn("지금 줄", asked[-1], "described again, with the words")

            with self.subTest(lyrics=lyrics):
                self.play(story)

    def test_lines_with_times_do_not_wait_for_the_ear(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            await settle()
            performance.clock(session, {"id": "song", "t": 19.5, "playing": True})
            self.ear.free.clear()
            self.late()
            await until(lambda: page.known() == page.lines() == WORDS)
            self.assertEqual((page.known(), page.lines()), (WORDS, WORDS))
            self.ear.free.set()
            await settle()
            self.assertEqual(page.lines(), WORDS, "better times do not send the words again")
        self.play(story)

    def test_the_first_lines_are_on_the_screen_before_the_ear_has_heard_the_song(self) -> None:
        """2026-12-23: the song had no line at all while it waited for its curtain, and the ear that makes the times exact."""
        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            await settle()
            performance.clock(session, {"id": "song", "t": 19.5, "playing": True})
            self.ear.free.clear()
            self.late()
            await until(lambda: page.lines() == WORDS)
            self.assertEqual(page.lines(), WORDS)
            self.assertFalse(self.ear.free.is_set(), "the ear has not been let go")
        self.play(story)

    def test_a_song_that_is_only_prepared_begins_with_them(self) -> None:
        async def story(session, page):
            session.spawn(performance.prepare(session.hello, self.track(lyrics_late=True), "test/model"))
            await settle()
            self.late()
            await settle()
            session.perform(self.track(lyrics=checked(SYNCED)))
            await settle()
            self.assertEqual(next(m for m in page.got if m.get("key") == "music")["value"]["lyrics"][0]["text"], WORDS[0])
            self.assertEqual(page.lines()[0], WORDS[0])
        self.play(story)

    def test_a_song_prepared_by_a_model_that_is_no_longer_chosen_is_prepared_anew(self) -> None:
        async def story(session, page):
            preparing = asyncio.create_task(performance.prepare(session.hello, self.track(lyrics=checked(SYNCED)), "old/model"))
            await settle()
            old = performance._known["song"]
            session.perform(self.track(lyrics=checked(SYNCED)))
            await settle()
            new = performance._known["song"]
            self.assertEqual((old.model, new.model), ("old/model", "test/model"))
            self.assertTrue(old.task.done() and preparing.done(), "nothing goes on writing for the old one")
            self.assertEqual(list(dict.fromkeys(page.lines())), WORDS)  # each may come again when the look of the song is decided: it takes its own place
        self.play(story)

    def test_whoever_waits_for_a_preparation_is_let_go_when_it_is_dropped_before_it_began(self) -> None:
        async def story(session, page):
            old, new = (performance._performance(self.track(), session.hello, model) for model in ("old/model", "test/model"))
            await settle()
            self.assertTrue(old.task.cancelled() and old.ready.is_set())
            self.assertIs(performance._known["song"], new)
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
        self.others.return_value = [checked(PLAIN, False)], []

        async def story(session, page):
            session.perform(self.track(lyrics_late=True))
            await settle()
            self.late(lyrics=[])
            await settled(0.05)
            await settle()
            self.assertEqual(page.known(), WORDS)
        self.play(story)


class ConfirmedTest(LateCase):
    """2026-12-23: "가사는 반드시 크로스체크 되어야 해." """

    def hear(self, track: dict, ear=None) -> tuple[list[dict], list[list[str]], list[str]]:
        """What songs.hear tells, what the ear was asked, and what the log says about the lyrics."""
        async def run():
            fake = ear or Ear()
            with mock.patch.object(songs, "ear", fake), mock.patch.object(songs.asyncio, "sleep", self.pause):
                return [part async for part in songs.hear(track)], getattr(fake, "asked", [])
        self.pauses: list[float] = []
        logging.disable(logging.NOTSET)
        with self.assertLogs("songs", "INFO") as told:
            parts, asked = asyncio.run(run())
        return parts, asked, [line.split(":", 2)[2] for line in told.output if "lyrics" in line]

    async def pause(self, seconds: float) -> None:
        self.pauses.append(seconds)

    def words(self, parts: list[dict]) -> list[str]:
        return [line["text"] for line in parts[-1]["lines"]]

    def test_one_source_is_confirmed_by_the_voice(self) -> None:
        parts, _, told = self.hear(self.track(lyrics=checked(PLAIN, False)))
        self.assertEqual((self.words(parts), parts[-1]["lyrics"]), (WORDS, PLAIN))
        self.assertRegex(told[0], r"lyrics song: confirmed by LRCLIB \+ ear 1.60, Hangul, 4 lines in \d")

    def test_unconfirmed_words_are_not_on_the_screen_while_the_ear_listens(self) -> None:
        async def story(session, page):
            self.ear.free.clear()
            session.perform(self.track(lyrics=checked(SYNCED, False)))
            await settle()
            performance.clock(session, {"id": "song", "t": 19.5, "playing": True})
            await settle()
            self.assertEqual((page.known(), page.lines()), ([], []))
            self.assertFalse([1 for call in self.writer.call_args_list if WORDS[0] in call.args[1]], "nor is anything made for them")
            self.ear.free.set()
            await settle()
            self.assertEqual(page.known(), WORDS)
            self.assertIn("지금 줄", page.lines())
        self.play(story)

    def test_without_the_ear_two_hands_are_enough_and_one_is_not(self) -> None:
        broken = mock.Mock(hear=mock.Mock(side_effect=OSError("no room on the card")))
        self.assertEqual(self.words(self.hear(self.track(lyrics=checked(SYNCED)), broken)[0]), WORDS)
        parts, _, told = self.hear(self.track(lyrics=checked(SYNCED, False)), broken)
        self.assertEqual((self.words(parts), parts[-1]["lyrics_check"]["confirmed"]), (WORDS, False), "one hand's words with times glide at them, unconfirmed")
        self.assertIn("nobody confirms them, they glide over the voice", told[0])
        parts, _, told = self.hear(self.track(lyrics=checked(PLAIN)), broken)  # two hands, but nobody knows when they are sung
        self.assertEqual(parts[-1]["lines"], [])
        self.assertIn("ear cannot tell", told[-1])

    def test_when_the_voice_sings_something_else_another_source_is_tried(self) -> None:
        self.others.return_value = [checked([{"text": "auch falsch"}]), checked(PLAIN, False)], []
        for play in ("first", "again"):  # nothing of the first play is there for the second
            with self.subTest(play=play):
                parts, asked, told = self.hear(self.track(lyrics=checked(WRONG)))
                self.assertEqual(parts[1], {"lyrics": [], "lines": []}, "the wrong ones are taken back before others are looked for")
                self.assertEqual((parts[-1]["lyrics"], self.words(parts)), (PLAIN, WORDS))
                self.assertEqual(asked, [[w["text"] for w in WRONG], [w["text"] for w in WRONG], ["auch falsch"], WORDS])  # the second: placed all the same
        self.assertEqual(self.others.call_count, 2)

    def test_the_ear_is_told_which_words_two_hands_have_written(self) -> None:
        """2026-12-25: Billie Jean, which seven people had written down alike, stayed without words: the ear asked too much of it."""
        self.others.return_value = [checked([{"text": "auch falsch"}]), checked(PLAIN, False)], []
        ear = Ear()
        self.hear(self.track(lyrics=checked(WRONG)), ear)
        self.assertEqual(ear.agreed, [True, False, True, False])  # the second ask only places the wrong ones: it is no judgement

    def test_what_nobody_confirms_is_not_shown_and_the_log_says_why(self) -> None:
        self.others.return_value = [checked([{"text": "auch falsch"}], False)], []
        parts, _, told = self.hear(self.track(lyrics=checked(WRONG, False)))
        self.assertEqual([part.get("lines") for part in parts[1:]], [[]])
        self.assertEqual(told, ["no lyrics for song: LRCLIB + ear 1.05; LRCLIB + ear 1.05"])
        self.assertEqual(self.hear(self.track("none"))[2], [told[0].replace("song", "none").rsplit("; ", 1)[0]])
        self.others.return_value = [], []
        self.assertEqual(self.hear(self.track("nobody"))[2], ["no lyrics for nobody: nobody has any"])

    def test_two_hands_bring_back_what_the_ear_refused_of_one_hand(self) -> None:
        """2026-12-26, 체포하겠어: one hand's words were refused by 1.16 against 1.20, and when the same words were found again, written by two
        hands, they were thrown away as the refused ones. So the song stayed without any until its end."""
        ear = Doubt()
        self.others.return_value = [checked(PLAIN)], []
        parts, asked, told = self.hear(self.track(lyrics=checked(PLAIN, False)), ear)
        self.assertEqual([part.get("lines") for part in parts[1:2]], [[]], "nothing of one hand is confirmed while the ear doubts it")
        self.assertEqual((asked, ear.agreed, ear.settled, self.others.call_args.kwargs["doubted"]), ([WORDS, WORDS, WORDS], [False, False, True], [False, True, False], [PLAIN]))
        self.assertEqual((parts[2]["lyrics"], parts[2]["lyrics_check"]["confirmed"]), (PLAIN, False), "the same words glide meanwhile")
        self.assertEqual((parts[-1]["lyrics"], self.words(parts)), (PLAIN, WORDS))
        self.assertTrue(any("lyrics song: confirmed by LRCLIB x2 (agreement 0.90) + ear 1.16, Hangul, 4 lines" in line for line in told))

    def test_what_the_ear_refused_outright_is_not_doubted(self) -> None:
        self.others.return_value = [], []
        parts, asked, _ = self.hear(self.track(lyrics=checked(WRONG, False)), Doubt())
        self.assertEqual((asked, self.others.call_args.kwargs["doubted"], [part.get("lines") for part in parts[1:]]),
                         ([[w["text"] for w in WRONG]] * 2, [], [[]]))  # asked to glide, and there is nothing it can place

    def test_what_nobody_confirms_is_shown_all_the_same_and_gives_way_to_what_does(self) -> None:
        """2026-12-26: "확인 안 되는 가사도 늦게라도 보여 줘", "gracefully 가사를 맞춰. 파형 분석을 통해서." Tick-Tack played three minutes without a line."""
        ear = Doubt()
        self.others.side_effect = [([], ["the web"]), ([checked(SYNCED)], [])]
        parts, asked, told = self.hear(self.track(lyrics=checked(PLAIN, False), duration_ms=300_000), ear)
        self.assertEqual([part.get("lines") for part in parts[1:2]], [[]], "nothing of one hand is confirmed")
        glided = parts[2]
        self.assertEqual((glided["lyrics"], glided["lyrics_check"]["confirmed"], [l["text"] for l in glided["lines"]]), (PLAIN, False, WORDS), "shown all the same")
        self.assertEqual((asked, ear.agreed, ear.settled), ([WORDS, WORDS, WORDS], [False, False, True], [False, True, False]))
        self.assertEqual((self.pauses, self.words(parts)), ([30], WORDS), "and the look-out goes on: its first round began while they glided")
        self.assertEqual((parts[-1]["lyrics"], parts[-1]["lyrics_check"]["confirmed"]), (SYNCED, True), "words that are confirmed take their place")
        self.assertIn("lyrics song: nobody confirms them, they glide over the voice: LRCLIB + ear 1.16, Hangul, 4 lines", told[0])
        self.assertTrue(any("lyrics song: confirmed by LRCLIB x2 (agreement 0.90) + ear 1.16" in line for line in told))

    def test_the_look_out_for_other_words_is_not_held_back_by_the_gliding(self) -> None:
        """CodeRabbit on #299: an ear that takes long over the settled ask must not keep the look-out for confirmed words from starting."""
        events: list[str] = []

        class Waiting(Doubt):
            async def hear(self, audio, lines, partial=False, transcribe=True, agreed=False, settle=False):
                if settle:
                    for _ in range(500):  # until the look-out is under way
                        if events:
                            break
                        await asyncio.to_thread(int)
                    events.append("glide went on")
                async for part in super().hear(audio, lines, partial, transcribe, agreed, settle):
                    yield part

        self.others.side_effect = lambda *_, **__: (events.append("looked") or ([], []))
        self.hear(self.track(lyrics=checked(PLAIN, False)), Waiting())
        self.assertEqual(events[:2], ["looked", "glide went on"])

    def test_of_what_nobody_confirms_the_nearest_to_being_sung_is_shown(self) -> None:
        wrong, near, far = [{"text": "auch falsch"}], [{"text": "가까운 줄"}], [{"text": "먼 줄"}]
        check, refused = {"by": ["the web"], "confirmed": False}, {"order": 1.05, "fits": False}
        self.assertIsNone(songs._likeliest([]))
        self.assertIs(songs._likeliest([(wrong, check, refused), (near, check, {"order": 1.16, "fits": False})])[0], near, "what it only doubted")
        kept = [{"text": "지난번에 들은 줄"}]
        self.assertIs(songs._likeliest([(wrong, check, refused), (kept, check, {"order": None, "fits": None})])[0], kept, "what it could not judge, over what it refused outright")
        self.assertIs(songs._likeliest([(wrong, check, refused), (far, {**check, "confirmed": True}, refused)])[0], far, "then by the hands")
        self.assertIs(songs._likeliest([(wrong, check, refused), (far, check, refused)])[0], wrong, "of equals the song's own words")

    def test_the_page_shows_what_nobody_confirms_from_where_the_song_is(self) -> None:
        self.others.return_value = [], []

        async def story(session, page):
            session.perform(self.track(lyrics=checked(PLAIN, False)))
            await until(lambda: page.known() == WORDS)
            performance.clock(session, {"id": "song", "t": 19.5, "playing": True})
            await settle()
            self.assertIn("지금 줄", page.lines())
            self.assertFalse(performance._known["song"].task.done())
        self.play(story, Doubt())

    def test_a_source_that_did_not_answer_is_asked_again_while_the_song_goes_on(self) -> None:
        self.others.side_effect = [([], ["the web"]), ([], ["the web"]), ([checked(PLAIN, False)], [])]
        parts, _, told = self.hear(self.track(duration_ms=300_000))
        self.assertEqual((self.words(parts), self.pauses), (WORDS, [0, 30, 60]))
        self.assertIn("no answer from the web", told[0])
        self.others.side_effect = [([], ["the web"])]
        self.hear(self.track("short", duration_ms=20_000))
        self.assertEqual(self.pauses, [0])

    def test_a_song_that_he_asks_for_again_is_made_anew_and_one_that_goes_on_is_not(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics=checked(SYNCED), anew=True))
            await until(lambda: self.ear.asked)  # a play that is over before it is heard is never heard
            await settle()
            first = performance._known["song"]
            session.perform(self.track(lyrics=checked(SYNCED)))  # the gateway has started anew
            await settle()
            self.assertIs(performance._known["song"], first)
            session.perform(self.track(lyrics=checked(SYNCED), anew=True))  # "처음부터 다시 틀어 줘"
            await settle()
            second = performance._known["song"]
            self.assertIsNot(second, first)
            self.assertTrue(first.task.done() and second.session is session)
            self.assertIsNot(second.concept, first.concept, "nor does it take over the world of the first")
            await until(lambda: len(self.ear.asked) > 1)
            self.assertEqual(self.ear.asked, [WORDS, WORDS], "and it is heard again")
        self.play(story)

    def test_what_was_prepared_for_a_play_that_did_not_come_is_not_used_later(self) -> None:
        async def story(session, page):
            for name in ("next", "song"):
                session.spawn(performance.prepare(session.hello, self.track(name), "test/model"))
            await settle()
            left = performance._known["next"]
            session.perform(self.track("song", anew=True))
            await settle()
            self.assertEqual(list(performance._known), ["song"])
            self.assertTrue(left.task.done() and left.concept.task.done())
            session.spawn(performance.prepare(session.hello, self.track("next"), "test/model"))
            await settle()
            performance.forget_prepared(session)  # he has stopped the music
            self.assertEqual(list(performance._known), ["song"])
        self.play(story)

    def test_the_stage_changes_to_the_right_words(self) -> None:
        self.others.return_value = [checked(PLAIN, False)], []

        async def story(session, page):
            self.ear.free.clear()
            session.perform(self.track(lyrics=checked(WRONG)))
            await settle()
            performance.clock(session, {"id": "song", "t": 19.5, "playing": True})
            await settle()
            self.assertEqual(page.known(), [w["text"] for w in WRONG])
            self.ear.free.set()
            await until(lambda: page.known() == WORDS and page.lines()[-len(WORDS):] == WORDS)
            self.assertEqual(page.known(), WORDS)
            self.assertEqual(page.lines()[-len(WORDS):], WORDS)
            self.assertFalse(performance._known["song"].task.done())
        self.play(story)


if __name__ == "__main__":
    unittest.main()
