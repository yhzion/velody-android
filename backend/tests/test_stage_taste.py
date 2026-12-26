"""What kind of music a song is: the shared keys, the record, and how it reaches the track, the page and the disk."""
import asyncio
import importlib.util
import json
import threading
import unittest
from pathlib import Path
from unittest import mock

from test_stage_late_lyrics import LENGTH, LateCase, settle, until
from test_stage_sandbox import STAGE, StageTest

import performance
import songs
import taste

STEPS = {"dance": [0.1, 0.1, 0.9, 0.9], "female": [0.9, 0.9, 0.1, 0.1], "voice": [0.9, 0.9, 0.9, 0.9], "acoustic": [0.2] * 4, "electronic": [0.7] * 4,
         "arousal": [0.2, 0.2, 0.8, 0.8], "valence": [0.5] * 4}
HEARD = {"genre": {"trot": 0.6, "kpop": 0.3, "jpop": 0.1}, "styles": {"Pop---Enka": 0.6, "Electronic---Disco": 0.2, "Hip Hop---Trap": 0.1}, "steps": STEPS,
         "words": {"film": 0.5, "happy": 0.4, "love": 0.2}, "every": 5.0}


class GenreTest(StageTest):
    @unittest.skipUnless(importlib.util.find_spec("numpy"), "needs numpy")
    def test_every_key_that_was_learnt_is_one_of_the_shared_ones(self) -> None:
        import numpy
        learnt = numpy.load(STAGE / "palate_genres.npz")
        self.assertEqual(set(learnt["keys"].tolist()), set(taste.GENRES) - {"soundtrack", "carol"}, "each can be heard, no other is told")
        self.assertEqual((learnt["weight"].shape, learnt["bias"].shape), ((768, 25), (25,)))
        self.assertLessEqual({key for keys in taste.ELSEWHERE.values() for key in keys}, set(taste.GENRES))

    def test_the_words_decide_between_what_sounds_alike(self) -> None:
        heard = {"kpop": 0.4, "jpop": 0.35, "pop": 0.25}
        self.assertEqual([taste.genres(heard, tongue)[0][0] for tongue in ("ko", "ja", "", None)], ["kpop", "jpop", "pop", "kpop"])

    def test_the_sound_leads(self) -> None:
        for language in ("ko", "ja", "", None):
            self.assertEqual(taste.genres({"metal": 0.9, "kpop": 0.05, "jpop": 0.05}, language)[0][0], "metal")
        self.assertEqual(taste.genres({"kpop": 0.95, "pop": 0.05}, "")[0][0], "kpop", "it may be sung in English")

    def test_probabilities_stay_probabilities(self) -> None:
        self.assertAlmostEqual(sum(p for _, p in taste.genres({"kpop": 0.4, "jpop": 0.35, "pop": 0.25}, "ko")), 1.0, 2)

    def test_language_of_a_song(self) -> None:
        self.assertEqual(taste.tongue({"title": "Fly", "artist": "Epik High", "lyrics": [{"text": "힘든가요 내가 짐이 돼버린"}]}), "ko")
        self.assertEqual(taste.tongue({"title": "夜に駆ける", "artist": "YOASOBI"}), "ja")
        self.assertEqual(taste.tongue({"title": "Jolene", "artist": "Dolly Parton", "lyrics": [{"text": "I'm begging of you"}]}), "")
        self.assertIsNone(taste.tongue({"title": "Next Level", "artist": "aespa"}), "that may be anything")


class RecordTest(StageTest):
    def test_what_changes_is_told_by_section(self) -> None:
        beats = {"sections": [0.0, 10.0], "duration": 20.0, "fps": 1, "energy": [0.2] * 10 + [1.0] * 10}
        told = taste.record({**HEARD, "from": "whole"}, {"title": "꽃", "artist": "가수"}, beats)
        self.assertEqual(told["genre"][0][0], "trot")
        self.assertEqual(told["style"][0], ["enka", 0.6])
        self.assertEqual(told["mood"], {"valence": 0.5, "arousal": 0.5, "words": ["happy", "love"]})
        self.assertEqual(told["energy"], [0.2, 1.0])
        self.assertEqual([(s["start"], s["end"], s["dance"], s["voice"]) for s in told["sections"]], [(0.0, 10.0, 0.1, "female"), (10.0, 20.0, 0.9, "male")])
        self.assertEqual(told["voice"], "mixed")

    def test_a_section_after_the_last_step_has_the_last_one(self) -> None:
        beats = {"sections": [0.0, 20.5], "duration": 21.0, "fps": 1, "energy": [0.5] * 21}
        self.assertEqual(taste.record({**HEARD, "from": "whole"}, {}, beats)["sections"][1]["dance"], 0.9)

    def test_nobody_sings(self) -> None:
        self.assertEqual(taste.record({**HEARD, "steps": {**STEPS, "voice": [0.1] * 4}, "from": "part"}, {})["voice"], "none")


class Tongue:
    """Stands for the process: answers with what it is told to, after `free`."""

    def __init__(self, *answers):
        self.answers, self.asked, self.free = list(answers), [], asyncio.Event()
        self.free.set()

    async def ask(self, last, patience, **question):
        self.asked.append(question)
        await self.free.wait()
        answer = self.answers.pop(0)
        if isinstance(answer, Exception):
            raise answer
        yield {"id": 0, "took": 0.4, **answer}


class SongTest(LateCase):
    def told(self, page) -> list[dict]:
        return [m["value"] for m in page.got if m["type"] == "data" and m["key"] == "taste"]

    def test_first_a_part_then_the_whole_then_its_sections_in_every_play(self) -> None:
        async def story(session, page):
            tongue = Tongue({**HEARD, "genre": {"kpop": 0.9}}, HEARD)
            tongue.free.clear()  # only a song that has its screen is told of it by itself (what is known before: the next test)
            with mock.patch.object(taste, "palate", tongue):
                session.perform(self.track("노래"))
                await until(lambda: "play" in [m["type"] for m in page.got])
                tongue.free.set()
                await until(lambda: len(self.told(page)) == 2)
            self.assertEqual([q["part"] for q in tongue.asked], [[taste.INSIDE * (LENGTH - taste.PART_S), taste.PART_S], None])
            told = self.told(page)
            self.assertEqual([(t["id"], t["genre"][0][0], t["from"], "energy" in t) for t in told],
                             [("노래", "kpop", "part", False), ("노래", "trot", "whole", True)])
            self.assertEqual(taste.genre(performance._known["노래"].track), "trot")
        for play in ("first", "again"):
            with self.subTest(play=play):
                self.play(story)

    def test_what_is_known_before_the_song_has_its_screen_comes_with_the_music(self) -> None:
        """2026-12-26: the release of 1.2.29 failed twice because the test above left it to chance which of the two came first."""
        up = threading.Event()
        self.addCleanup(up.set)

        def troupe(track):
            up.wait(5)
            return "", []

        async def story(session, page):
            with mock.patch.object(taste, "palate", Tongue({**HEARD, "genre": {"kpop": 0.9}}, HEARD)), mock.patch.object(performance, "_troupe", troupe):
                session.perform(self.track("노래"))
                await until(lambda: "노래" in performance._known and "energy" in performance._known["노래"].track.get("taste", {}))
                self.assertNotIn("play", [m["type"] for m in page.got])
                up.set()
                await until(lambda: "play" in [m["type"] for m in page.got])
            music = [m["value"] for m in page.got if m["type"] == "data" and m["key"] == "music"]
            self.assertEqual([(m["taste"]["genre"][0][0], m["taste"]["from"]) for m in music[:1]], [("trot", "whole")])
        self.play(story)

    def test_the_ear_has_the_machine_first(self) -> None:
        async def story(session, page):
            self.ear.free.clear()
            tongue = Tongue(HEARD, HEARD)
            with mock.patch.object(taste, "palate", tongue):
                session.perform(self.track("song"))
                await settle()
                self.assertEqual([q["part"] is None for q in tongue.asked], [False], "a part of it is all that is heard meanwhile")
                self.ear.free.set()
                await settle()
                self.assertEqual([q["part"] is None for q in tongue.asked], [False, True])
        self.play(story)

    def test_a_song_never_waits_for_it(self) -> None:
        for answer in (RuntimeError("the listener is gone"), FileNotFoundError("it was never installed"), {"styles": None}):
            async def story(session, page):
                with mock.patch.object(taste, "palate", Tongue(answer)):
                    session.perform(self.track("song"))
                    await settle()
                p = performance._known["song"]
                self.assertFalse(p.task.done())
                self.assertIn("play", [m["type"] for m in page.got])
                self.assertIsNone(taste.genre(p.track))
            with self.subTest(answer=answer):
                self.play(story)

    def test_a_slow_one_keeps_nothing_back_and_does_not_outlive_the_song(self) -> None:
        async def story(session, page):
            tongue = Tongue(HEARD)
            tongue.free.clear()
            with mock.patch.object(taste, "palate", tongue):
                session.perform(self.track("song"))
                await settle()
                self.assertIn("play", [m["type"] for m in page.got])
                p = performance._known["song"]
                performance.clock(session, {"id": "song", "t": LENGTH + 1.0, "playing": True})
                async with asyncio.timeout(5):
                    await asyncio.wait([p.task])
        self.play(story)


def load_palate():
    spec = importlib.util.spec_from_file_location("palate_under_test", STAGE / "palate.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@unittest.skipUnless(importlib.util.find_spec("numpy"), "needs numpy")
class PalateTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        import numpy
        cls.np, cls.palate = numpy, load_palate()

    def test_a_tone_stands_in_the_band_of_its_height(self) -> None:
        t = self.np.arange(self.palate.RATE, dtype=self.np.float32) / self.palate.RATE
        low, high = (self.palate.spectrogram(self.np.sin(2 * self.np.pi * f * t))[10:-10].mean(0).argmax() for f in (440, 4000))
        self.assertEqual((int(low), int(high)), (13, 74))

    def test_looks_never_reach_over_the_end(self) -> None:
        rows = self.np.arange(400 * 96, dtype=self.np.float32).reshape(400, 96)
        looks = self.palate.patches(rows, 187)
        self.assertEqual(looks.shape, (3, 187, 96))
        self.assertEqual(looks[-1][-1][0], rows[-1][0])
        self.assertEqual(self.palate.patches(rows[:50], 128).shape, (1, 128, 96))


if __name__ == "__main__":
    unittest.main()
