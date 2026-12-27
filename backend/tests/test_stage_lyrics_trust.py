"""Lyrics come only from trusted text: the ear transcribes only when asked."""
import asyncio
import importlib.util
import json
import sys
import types
import unittest
from unittest import mock

import numpy as np

from test_stage_sandbox import STAGE, StageTest

import songs

BEATS = {"tempo": 120, "beats": [0.0], "downbeats": [0.0], "sections": [], "duration": 30.0, "fps": 1,
         **{k: [0.5] * 30 for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}


class FakeEar:
    def __init__(self, parts: tuple[dict, ...] = ()):
        self.calls: list[dict] = []
        self.parts = parts or ({"beats": BEATS, "took": 1.0}, {"lines": [], "match": 0.0, "took": 1.0})

    async def hear(self, audio, lines, partial=False, transcribe=True, agreed=False, settle=False):
        self.calls.append({"audio": audio, "lines": lines, "partial": partial, "transcribe": transcribe, "agreed": agreed, "settle": settle})
        for part in self.parts:
            yield dict(part)


def collect(async_iterator) -> list[dict]:
    async def go():
        return [part async for part in async_iterator]
    return asyncio.run(go())


class EarRequestTest(unittest.TestCase):
    """What songs.Ear asks the resident aligner to do."""

    def listen(self, *args, **kwargs):
        ear = songs.Ear()
        ear.wake = mock.AsyncMock()
        parts = ({"beats": BEATS}, {"lines": [{"n": 0, "text": "가"}], "match": 0.5})
        received: list[dict] = []

        class Stdin:
            def write(self, data: bytes) -> None:
                request = json.loads(data)
                received.append(request)
                for part in parts:
                    ear.asked[request["id"]].put_nowait(part)

        ear.process = types.SimpleNamespace(stdin=Stdin())

        async def go():
            return [part async for part in ear.hear(*args, **kwargs)]

        return asyncio.run(go()), received, parts

    def test_request_carries_transcribe_flag_and_known_lines(self) -> None:
        lines = [{"text": "첫 줄"}, {"text": "둘째 줄"}]
        out, received, parts = self.listen("one.wav", lines, partial=True, transcribe=False, agreed=True)
        self.assertEqual(out, list(parts))
        request = received[0]
        self.assertEqual(request["audio"], "one.wav")
        self.assertEqual(request["lines"], lines)
        self.assertIs(request["partial"], True)
        self.assertIs(request["transcribe"], False)
        self.assertIs(request["agreed"], True)

    def test_transcribe_defaults_to_true_and_is_still_sent(self) -> None:
        out, received, parts = self.listen("two.wav", None)
        self.assertEqual(out, list(parts))
        request = received[0]
        self.assertEqual(request["audio"], "two.wav")
        self.assertIsNone(request["lines"])
        self.assertIs(request["partial"], False)
        self.assertIs(request["transcribe"], True)

    def test_settle_is_sent_only_when_asked_for(self) -> None:
        lines = [{"text": "첫 줄"}]
        self.assertIs(self.listen("three.wav", lines)[1][0].get("settle"), False)
        self.assertIs(self.listen("three.wav", lines, settle=True)[1][0].get("settle"), True)


class SongsHearTest(StageTest):
    """Which lyrics songs.hear trusts and what it asks the ear."""

    def test_no_known_lyrics_disables_transcription(self) -> None:
        for lyrics in ([], None):
            with self.subTest(lyrics=lyrics):
                track = {"id": f"radio-{lyrics}", "title": "방송", "path": "/tmp/radio.m4a"}
                if lyrics is not None:
                    track["lyrics"] = lyrics
                fake = FakeEar()
                with mock.patch.object(songs, "ear", fake):
                    parts = collect(songs.hear(track))
                self.assertEqual(fake.calls, [{"audio": "/tmp/radio.m4a", "lines": None, "partial": False, "transcribe": False, "agreed": False, "settle": False}])
                self.assertEqual(parts[-1]["lines"], [])

    def test_known_web_lyrics_without_times_are_passed_for_alignment(self) -> None:
        track = {"id": "web-1", "title": "노래", "path": "/tmp/web.m4a",
                 "lyrics": [{"text": "첫 줄"}, {"text": "둘째 줄"}]}
        aligned = [{"n": 0, "t": 1.0, "end": 2.0, "text": "첫 줄", "chars": [1.0, 1.5, 2.0]},
                   {"n": 1, "t": 3.0, "end": 4.0, "text": "둘째 줄", "chars": [3.0, 3.5, 4.0]}]
        fake = FakeEar(({"beats": BEATS, "took": 1.0}, {"lines": aligned, "match": 0.7, "took": 1.0}))
        with mock.patch.object(songs, "ear", fake):
            parts = collect(songs.hear(track))
        self.assertEqual(fake.calls, [{"audio": "/tmp/web.m4a", "lines": [{"text": "첫 줄"}, {"text": "둘째 줄"}],
                                       "partial": False, "transcribe": True, "agreed": False, "settle": False}])
        self.assertEqual(parts[-1]["lines"], aligned)


def load_align():
    """align.py runs in its own GPU environment; load its source with light stubs for model libraries."""
    torch = types.ModuleType("torch")
    torch.Tensor = object
    torch_nn = types.ModuleType("torch.nn")
    torch_nn.functional = types.ModuleType("torch.nn.functional")
    torch.nn = torch_nn
    torchaudio = types.ModuleType("torchaudio")
    torchaudio.__path__ = []
    functional = types.ModuleType("torchaudio.functional")
    functional.forced_align = mock.Mock()
    functional.merge_tokens = mock.Mock()
    functional.resample = mock.Mock()
    pipelines = types.ModuleType("torchaudio.pipelines")
    pipelines.HDEMUCS_HIGH_MUSDB_PLUS = mock.Mock()
    pipelines.MMS_FA = mock.Mock()
    torchaudio.functional = functional
    torchaudio.pipelines = pipelines
    analyze = types.ModuleType("analyze")
    analyze.RATE = 44100
    analyze.Pulse = mock.Mock()
    analyze.loudness = mock.Mock()
    analyze.measure = mock.Mock()
    stubs = {"torch": torch, "torch.nn": torch_nn, "torch.nn.functional": torch_nn.functional,
             "torchaudio": torchaudio, "torchaudio.functional": functional, "torchaudio.pipelines": pipelines,
             "analyze": analyze}
    with mock.patch.dict(sys.modules, stubs):
        spec = importlib.util.spec_from_file_location("align_under_test", STAGE / "align.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


class AlignHearTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.align = load_align()

    def listen(self, request: dict, follow=None, place=None, glide=None):
        ear = self.align.Ear.__new__(self.align.Ear)
        mix = mock.Mock()
        mix.mean.return_value = "mono"
        ear.pulse = None
        ear.isolate = mock.Mock(return_value="voice")
        ear.sounds = mock.Mock(return_value=("sounds", 0.02))
        ear.hush = mock.Mock()
        ear.follow = mock.Mock(return_value=follow or ([], 0.0, 0.0))
        ear.place = mock.Mock(return_value=place or [])
        ear.glide = mock.Mock(return_value=glide or [])
        ear.overhear = mock.Mock(return_value=([{"n": 0, "t": 2.0, "text": "들리는 말"}], 0.8))
        with mock.patch.object(self.align, "decode", return_value=mix), \
                mock.patch.object(self.align, "measure", return_value={"duration": 30.0}), \
                mock.patch.object(self.align, "loudness", return_value="env"), \
                mock.patch.object(self.align, "finish"):
            parts = list(ear.hear(request))
        return parts, ear

    def test_transcribe_false_skips_overhear(self) -> None:
        parts, ear = self.listen({"audio": "a.wav", "lines": None, "partial": False, "transcribe": False})
        ear.overhear.assert_not_called()
        self.assertEqual(parts, [{"beats": {"duration": 30.0}}, {"lines": [], "match": 0.0}])

    def test_missing_or_true_transcribe_still_overhears(self) -> None:
        for request in ({"audio": "a.wav"}, {"audio": "a.wav", "transcribe": True}):
            with self.subTest(request=request):
                parts, ear = self.listen(request)
                ear.overhear.assert_called_once()
                self.assertEqual(parts[-1], {"lines": [{"n": 0, "t": 2.0, "text": "들리는 말"}], "match": 0.8})

    def test_known_lines_without_times_are_still_aligned(self) -> None:
        aligned = [{"n": 0, "t": 1.0, "text": "첫 줄", "chars": [1.0]}, {"n": 1, "t": 3.0, "text": "둘째 줄", "chars": [3.0]}]
        request = {"audio": "a.wav", "lines": [{"text": "첫 줄"}, {"text": "둘째 줄"}], "transcribe": False}
        parts, ear = self.listen(request, follow=(aligned, 0.55, 1.6))
        ear.follow.assert_called_once()
        self.assertEqual(ear.follow.call_args.args[2], [{"text": "첫 줄", "n": 0}, {"text": "둘째 줄", "n": 1}])
        ear.overhear.assert_not_called()
        self.assertEqual(parts[-1], {"lines": aligned, "match": 0.55, "order": 1.6, "fits": True})

    def test_what_the_ear_takes_from_two_hands_is_what_the_stage_doubts_of_one(self) -> None:
        """2026-12-26, 체포하겠어: 1.16 was refused from one hand, and is what the ear takes from two."""
        self.assertEqual(songs.AGREED, self.align.AGREED)
        request = {"audio": "a.wav", "lines": [{"text": "첫 줄"}], "transcribe": False}
        self.assertFalse(self.listen(request, follow=([], 0.19, 1.16))[0][-1]["fits"])
        self.assertTrue(self.listen({**request, "agreed": True}, follow=([], 0.19, 1.16))[0][-1]["fits"])

    def test_a_song_that_repeats_its_hook_is_held_against_words_and_not_against_its_own_lines_in_another_order(self) -> None:
        """2026-12-25, Billie Jean: its lines in another order are nearly the same lines, so the right words fitted no better than the shuffled ones and were refused."""
        texts = ["사랑해 사랑해 오늘도", "사랑해 사랑해 오늘도", "사랑해 사랑해 내일도", "사랑해 사랑해 오늘도", "사랑해 사랑해 내일도", "너만 보고 싶어 오늘도"]
        asked = []

        def place(p, step, lines, unsung=False):
            asked.append(list(lines))
            return [{"chars": [float(n)], "sure": 0.5} for n, _ in enumerate(lines)]

        ear = self.align.Ear.__new__(self.align.Ear)
        ear.place = place
        ear.near = mock.Mock(return_value=None)
        ear.follow(None, 0.02, [{"text": text, "n": n} for n, text in enumerate(texts)], None)
        others = [lines for lines in asked if lines != texts]
        self.assertEqual(len(others), 2)
        for lines in others:
            self.assertEqual(len(lines), len(texts))
            self.assertTrue(any(line not in texts for line in lines), "these are the song's own lines, only in another order")

    def test_words_nobody_confirms_are_placed_by_the_wave_when_asked_to_settle(self) -> None:
        """2026-12-26: "확인 안 되는 가사도 늦게라도 보여 줘", "gracefully 가사를 맞춰. 파형 분석을 통해서"."""
        placed, glided = [{"chars": [2.0], "sure": 0.1}], [{"n": 0, "t": 2.0, "end": 5.0, "text": "첫 줄", "chars": [2.0]}]
        lines, request = [{"text": "첫 줄"}], {"audio": "a.wav", "transcribe": False}
        parts, ear = self.listen({**request, "lines": lines, "settle": True}, follow=([], 0.19, 1.16), place=placed, glide=glided)
        self.assertEqual(ear.glide.call_args.args[:2], (placed, [{"text": "첫 줄", "n": 0}]))
        self.assertEqual(parts[-1], {"lines": glided, "match": 0.19, "order": 1.16, "fits": False})
        ear = self.listen({**request, "lines": lines}, follow=([], 0.19, 1.16), place=placed, glide=glided)[1]
        ear.place.assert_not_called()
        ear.glide.assert_not_called()  # not asked to: nothing is placed
        near = [{"n": 0, "t": 2.0, "text": "첫 줄", "chars": [2.0]}]
        parts, ear = self.listen({**request, "lines": lines, "settle": True}, follow=(near, 0.19, 1.0), place=placed, glide=glided)
        ear.glide.assert_not_called()  # placed already, around the times they came with
        self.assertEqual(parts[-1]["lines"], near)

    def wave(self, *spans: tuple[float, float], seconds: float = 30.0) -> np.ndarray:
        """The loudness of a voice that sings in these spans."""
        env = np.zeros(int(seconds * self.align.FINE))
        for a, b in spans:
            env[int(a * self.align.FINE): int(b * self.align.FINE)] = 0.8
        return env

    def glided(self, env: np.ndarray, path: list, texts=("첫 줄", "둘째 줄", "셋째 줄", "넷째 줄"), times=None) -> list[tuple[float, float]]:
        """Where the glide has every line begin and end, in seconds."""
        lines = [{"n": n, "text": text, **({"t": t} if times else {})} for n, (text, t) in enumerate(zip(texts, times or [None] * len(texts)))]
        return [(round(l["t"], 2), round(l["end"], 2)) for l in self.align.Ear.glide(self.align.Ear.__new__(self.align.Ear), path, lines, env, 30.0)]

    def test_each_line_lies_where_its_letters_fitted_the_voice_however_unsure(self) -> None:
        path = [{"chars": [5.2], "sure": 0.05}, {"chars": [7.0], "sure": 0.01}, {"chars": [12.3], "sure": 0.02}, {"chars": [17.0], "sure": 0.03}]
        self.assertEqual(self.glided(self.wave((5, 10), (12, 20)), path), [(5.2, 7.0), (7.0, 10.01), (12.3, 17.0), (17.0, 20.01)])

    def test_a_line_is_kept_graceful_by_the_wave(self) -> None:
        env, place = self.wave((5, 10), (12, 20)), lambda t: {"chars": [t], "sure": 0.02}
        self.assertEqual(self.glided(env, [place(5.2), place(10.6), place(13.0)], texts=("a", "b", "c")),
                         [(5.2, 10.01), (11.99, 13.0), (13.0, 19.0)])  # in silence a line waits for the voice
        self.assertEqual(self.glided(env, [place(5.2), place(11.7), place(15.0)], texts=("a", "b", "c")),
                         [(5.2, 10.01), (11.7, 15.0), (15.0, 20.01)])  # just before the voice comes back it stays where the path put it
        self.assertEqual(self.glided(env, [place(5.2), None, place(13.0)], texts=("첫 줄", "둘째 줄", "셋째 줄")),
                         [(5.2, 8.32), (8.32, 10.01), (13.0, 19.0)])  # left out by the path: its share of the way between its neighbours
        self.assertEqual(self.glided(env, [place(5.2), place(25.0)], texts=("a", "b")), [(5.2, 10.01)])  # beyond the singing: not sung here
        self.assertEqual(self.glided(env, [place(5.0), place(5.05)], texts=("a", "b")), [(5.0, 10.01)])  # never two at once: the second is left out
        self.assertEqual(self.glided(self.wave(), [place(5.0)], texts=("a",)), [])  # nobody sings
        lets = self.wave((5, 5.3), (9, 20))
        self.assertEqual(self.glided(lets, [place(5.0), place(9.0)], texts=("가나" * 20, "파하")), [(9.0, 15.0)])  # the voice lets go first: left out
        self.assertEqual(self.glided(lets, [place(5.0), place(9.0)], texts=("파하", "가나")), [(5.0, 5.31), (9.0, 15.0)])  # a short line is sung in that time
        lines = self.align.Ear.glide(self.align.Ear.__new__(self.align.Ear), [None, place(5.2), place(7.0)],
                                     [{"n": n, "text": text} for n, text in enumerate(("♪", "둘째 줄", "셋째 줄"))], env, 30.0)
        self.assertEqual([(l["n"], l["t"], round(l["end"], 2)) for l in lines], [(1, 5.2, 7.0), (2, 7.0, 10.01)])  # what the path leaves out at the start costs only itself

    def test_a_lines_letters_are_where_the_aligner_placed_them_never_spread_over_an_instrumental(self) -> None:
        """Spread evenly over all the time till the next line, a line before a long instrumental would linger there: in a trial before 1.2.29 one
        ended 57 s past what the ear confirmed of it."""
        ear, env = self.align.Ear.__new__(self.align.Ear), self.wave((5, 40), seconds=60.0)
        lines = [{"n": n, "text": text} for n, text in enumerate(("가나다라", "마바사아"))]
        after, slow = {"chars": [30.0], "sure": 0.01}, {"chars": [5.0, 9.0, 13.0, 20.0], "sure": 0.01}
        out = ear.glide([slow, after], lines, env, 60.0)
        self.assertEqual(([(l["t"], round(l["end"], 2)) for l in out], [round(c, 2) for c in out[0]["chars"]]),
                         ([(5.0, 14.9), (30.0, 36.0)], [5.0, 6.04, 7.08, 8.9]))  # never spread slower than a line is sung
        out = ear.glide([{**slow, "chars": [5.0, 5.6, 6.3, 7.0]}, after], lines, env, 60.0)
        self.assertEqual(([round(c, 2) for c in out[0]["chars"]], round(out[0]["end"], 2)), ([5.0, 5.6, 6.3, 7.0], 13.0))  # letter by letter, then held at most six seconds

    def test_what_would_flash_by_faster_than_anybody_sings_is_left_out(self) -> None:
        """2026-12-26: "gracefully 가사를 맞춰". Lines the path squeezes into less time than anybody sings them in are no lines of what is sung
        here: left out, so that nothing flashes by, and the song is not pushed (Tick-Tack's first eight lines came in six seconds)."""
        env, place = self.wave((5, 20)), lambda t: {"chars": [t], "sure": 0.02}
        forty = "가나다라마바사아자차카타파하" * 2 + "가나다라마바사아자차카타"
        self.assertEqual(self.glided(env, [place(5.0), place(5.1), place(5.2), place(9.0)], texts=(forty, forty, forty, "파하")),
                         [(5.0, 9.0), (9.0, 15.0)])
        self.assertEqual(self.glided(env, [place(5.0), place(5.7), place(6.4), place(9.0)], texts=(forty, forty, forty, "파하")),
                         [(5.0, 5.7), (5.7, 6.4), (6.4, 9.0), (9.0, 15.0)])  # sung at 57 letters a second: kept

    def test_where_no_letter_can_be_told_from_the_voice(self) -> None:
        env, nothing = self.wave((5, 10), (12, 20)), [None] * 4
        self.assertEqual(self.glided(env, nothing, times=[5.5, 12.5, 18.0]), [(5.5, 8.19), (12.5, 15.8), (18.0, 20.01)])  # the times they came with
        self.assertEqual(self.glided(env, nothing, times=[5.5, 10.5, 18.0]), [(5.5, 8.19), (11.99, 15.29), (18.0, 20.01)])
        self.assertEqual(self.glided(env, nothing), [(4.99, 7.36), (7.36, 10.01), (12.89, 16.19), (16.45, 19.75)])  # each after its share of the singing
        self.assertEqual(self.glided(self.wave(), nothing), [])
        self.assertEqual(self.glided(env, nothing, times=[5.5, 35.0, 40.0]), [(5.5, 8.19)])  # beyond the recording: not sung here

    def test_finishing_never_puts_a_line_back_before_the_one_before_is_done(self) -> None:
        """CodeRabbit on #299: a line is moved back to the breath it is sung on, but never into the line before."""
        lines = [{"n": 0, "t": 5.0, "end": 5.25, "text": "a", "chars": [5.0]}, {"n": 1, "t": 5.25, "end": 9.0, "text": "b", "chars": [5.25]}]
        self.align.finish(lines, self.wave((5, 20)), 30.0)
        self.assertEqual((lines[0]["t"], lines[0]["end"], lines[1]["t"]), (5.0, 5.25, 5.25))

    def test_known_lines_never_fall_back_to_heard_text(self) -> None:
        request = {"audio": "a.wav", "lines": [{"text": "첫 줄"}], "transcribe": True}
        parts, ear = self.listen(request, follow=([], 0.18, 1.1))
        ear.follow.assert_called_once()
        ear.overhear.assert_not_called()
        self.assertEqual(parts[-1], {"lines": [], "match": 0.18, "order": 1.1, "fits": False})


if __name__ == "__main__":
    unittest.main()
