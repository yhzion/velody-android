"""What kind of music a song is: from the styles that are heard to the shared keys, and how the record reaches the track, the page and the disk."""
import asyncio
import importlib.util
import json
import unittest
from pathlib import Path
from unittest import mock

from test_stage_late_lyrics import LENGTH, LateCase, settle
from test_stage_sandbox import STAGE, StageTest

import performance
import songs
import taste

STEPS = {"dance": [0.1, 0.1, 0.9, 0.9], "female": [0.9, 0.9, 0.1, 0.1], "voice": [0.9, 0.9, 0.9, 0.9], "acoustic": [0.2] * 4, "electronic": [0.7] * 4,
         "arousal": [0.2, 0.2, 0.8, 0.8], "valence": [0.5] * 4}
HEARD = {"styles": {"Pop---Enka": 0.6, "Electronic---Disco": 0.2}, "steps": STEPS, "words": {"film": 0.5, "happy": 0.4, "love": 0.2}, "every": 5.0}


def best(styles: dict, tongue: str) -> str:
    return taste.genres(styles, tongue)[0][0]


class GenreTest(StageTest):
    def test_every_key_is_one_of_the_shared_ones(self) -> None:
        named = {key for _, share in taste.STYLES for key in share} | {key for tongue in taste.SUNG_IN.values() for part in tongue.values() for key in part}
        self.assertEqual({key for key in named if not key.startswith("*")}, set(taste.GENRES) - {"soundtrack", "carol"}, "each can be heard, no other is told")
        self.assertEqual({key for key in named if key.startswith("*")}, set(taste.SUNG_IN["ko"]) & {k for k in named if k.startswith("*")})
        for tongue in taste.SUNG_IN.values():
            self.assertLessEqual({"*kayo", "*old", "*world"}, tongue.keys())

    def test_the_language_tells_what_a_style_of_the_shops_is(self) -> None:
        old, folk = {"Pop---Kayōkyoku": 0.6, "Pop---Enka": 0.4}, {"Folk, World, & Country---Hindustani": 0.5}
        self.assertEqual((best(old, "ko"), best({"Pop---Kayōkyoku": 0.6, "Pop---City Pop": 0.5}, "ja")), ("trot", "citypop"))
        self.assertEqual((best(folk, "ko"), best(folk, "")), ("gugak", "folk"))

    def test_the_sound_leads(self) -> None:
        for language in ("ko", "ja", ""):
            self.assertEqual(best({"Rock---Thrash": 0.9, "Rock---Heavy Metal": 0.8}, language), "metal")
            self.assertEqual(best({"Jazz---Hard Bop": 0.9}, language), "jazz")

    def test_probabilities_are_ordered_and_never_more_than_one(self) -> None:
        told = taste.genres({"Rock---Punk": 0.9, "Rock---Hard Rock": 0.8, "Blues---Electric Blues": 0.7}, "")
        self.assertEqual([k for k, _ in told], ["punk", "rock", "blues"])
        self.assertLessEqual(sum(p for _, p in told), 1.001)
        self.assertLess(taste.genres({"Rock---Punk": 0.1}, "")[0][1], 0.2, "what is hardly heard is not made certain")

    def test_language_of_a_song(self) -> None:
        self.assertEqual(taste.tongue({"title": "Fly", "artist": "Epik High", "lyrics": [{"text": "힘든가요 내가 짐이 돼버린"}]}), "ko")
        self.assertEqual(taste.tongue({"title": "夜に駆ける", "artist": "YOASOBI"}), "ja")
        self.assertEqual(taste.tongue({"title": "Jolene", "artist": "Dolly Parton"}), "")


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

    def test_first_a_part_then_the_whole_then_its_sections_and_the_next_time_at_once(self) -> None:
        track = self.track("노래")

        async def first(session, page):
            tongue = Tongue({**HEARD, "styles": {"Pop---K-pop": 0.9}}, HEARD)
            with mock.patch.object(taste, "palate", tongue):
                session.perform(track)
                await settle()
            self.assertEqual([q["part"] for q in tongue.asked], [[taste.INSIDE * (LENGTH - taste.PART_S), taste.PART_S], None])
            told = self.told(page)
            self.assertEqual([(t["id"], t["genre"][0][0], t["from"], "energy" in t) for t in told],
                             [("노래", "kpop", "part", False), ("노래", "trot", "whole", False), ("노래", "trot", "whole", True)])
            self.assertEqual(taste.genre(performance._known["노래"].track), "trot")

        async def again(session, page):
            with mock.patch.object(taste, "palate", Tongue()):  # which has no answer
                session.perform(self.track("노래"))
                await settle()
            self.assertEqual(taste.genre(performance._known["노래"].track), "trot")
        self.play(first)
        self.play(again)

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
                p.changed.set()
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
