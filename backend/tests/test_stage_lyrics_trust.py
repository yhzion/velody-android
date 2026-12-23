"""Lyrics come only from trusted text: the ear transcribes only when asked, and songs never reuse overheard lyrics."""
import asyncio
import hashlib
import importlib.util
import json
import re
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import STAGE, StageTest

import songs

BEATS = {"tempo": 120, "beats": [0.0], "downbeats": [0.0], "sections": [], "duration": 30.0, "fps": 1,
         **{k: [0.5] * 30 for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}
STT_LINES = [{"n": 0, "t": 1.0, "end": 2.0, "text": "들리는 말", "chars": [1.0, 1.2, 1.4, 1.6]}]


class FakeEar:
    def __init__(self, parts: tuple[dict, ...] = ()):
        self.calls: list[dict] = []
        self.parts = parts or ({"beats": BEATS, "took": 1.0}, {"lines": [], "match": 0.0, "took": 1.0})

    async def hear(self, audio, lines, partial=False, transcribe=True):
        self.calls.append({"audio": audio, "lines": lines, "partial": partial, "transcribe": transcribe})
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
        out, received, parts = self.listen("one.wav", lines, partial=True, transcribe=False)
        self.assertEqual(out, list(parts))
        request = received[0]
        self.assertEqual(request["audio"], "one.wav")
        self.assertEqual(request["lines"], lines)
        self.assertIs(request["partial"], True)
        self.assertIs(request["transcribe"], False)

    def test_transcribe_defaults_to_true_and_is_still_sent(self) -> None:
        out, received, parts = self.listen("two.wav", None)
        self.assertEqual(out, list(parts))
        request = received[0]
        self.assertEqual(request["audio"], "two.wav")
        self.assertIsNone(request["lines"])
        self.assertIs(request["partial"], False)
        self.assertIs(request["transcribe"], True)


class SongsHearTest(StageTest):
    """Which lyrics songs.hear trusts and what it asks the ear."""

    def setUp(self) -> None:
        super().setUp()
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.heard = Path(temp.name) / "heard"
        self.heard.mkdir()
        patch = mock.patch.object(songs, "HEARD", self.heard)
        patch.start()
        self.addCleanup(patch.stop)

    def test_no_known_lyrics_disables_transcription(self) -> None:
        for lyrics in ([], None):
            with self.subTest(lyrics=lyrics):
                track = {"id": f"radio-{lyrics}", "title": "방송", "path": "/tmp/radio.m4a"}
                if lyrics is not None:
                    track["lyrics"] = lyrics
                fake = FakeEar()
                with mock.patch.object(songs, "ear", fake):
                    parts = collect(songs.hear(track))
                self.assertEqual(fake.calls, [{"audio": "/tmp/radio.m4a", "lines": None, "partial": False, "transcribe": False}])
                self.assertEqual(parts[-1]["lines"], [])

    def test_cached_heard_without_known_lyrics_keeps_beats_and_drops_lines(self) -> None:
        track = {"id": "radio-cached", "title": "방송", "path": "/tmp/radio.m4a", "lyrics": []}
        name = f"{re.sub(r'[^\w-]', '_', track['id'])}-{hashlib.sha1(b'[]').hexdigest()[:8]}.json"
        (self.heard / name).write_text(json.dumps({"beats": BEATS, "lines": STT_LINES, "match": 0.9}, ensure_ascii=False))
        fake = FakeEar()
        with mock.patch.object(songs, "ear", fake):
            parts = collect(songs.hear(track))
        self.assertEqual(fake.calls, [])
        self.assertEqual(parts, [{"beats": BEATS}, {"lines": [], "match": 0.9}])

    def test_known_web_lyrics_without_times_are_passed_for_alignment(self) -> None:
        track = {"id": "web-1", "title": "노래", "path": "/tmp/web.m4a",
                 "lyrics": [{"text": "첫 줄"}, {"text": "둘째 줄"}]}
        aligned = [{"n": 0, "t": 1.0, "end": 2.0, "text": "첫 줄", "chars": [1.0, 1.5, 2.0]},
                   {"n": 1, "t": 3.0, "end": 4.0, "text": "둘째 줄", "chars": [3.0, 3.5, 4.0]}]
        fake = FakeEar(({"beats": BEATS, "took": 1.0}, {"lines": aligned, "match": 0.7, "took": 1.0}))
        with mock.patch.object(songs, "ear", fake):
            parts = collect(songs.hear(track))
        self.assertEqual(fake.calls, [{"audio": "/tmp/web.m4a", "lines": [{"text": "첫 줄"}, {"text": "둘째 줄"}],
                                       "partial": False, "transcribe": True}])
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

    def listen(self, request: dict, follow=None):
        ear = self.align.Ear.__new__(self.align.Ear)
        mix = mock.Mock()
        mix.mean.return_value = "mono"
        ear.pulse = None
        ear.isolate = mock.Mock(return_value="voice")
        ear.sounds = mock.Mock(return_value=("sounds", 0.02))
        ear.hush = mock.Mock()
        ear.follow = mock.Mock(return_value=follow or ([], 0.0, 0.0))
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

    def test_known_lines_never_fall_back_to_heard_text(self) -> None:
        request = {"audio": "a.wav", "lines": [{"text": "첫 줄"}], "transcribe": True}
        parts, ear = self.listen(request, follow=([], 0.18, 1.1))
        ear.follow.assert_called_once()
        ear.overhear.assert_not_called()
        self.assertEqual(parts[-1], {"lines": [], "match": 0.18, "order": 1.1, "fits": False})


if __name__ == "__main__":
    unittest.main()
