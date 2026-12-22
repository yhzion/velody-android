"""Media beats in a performance: line windows, late assets skipped, and at most sixteen beats planned."""
import asyncio
import unittest
from types import SimpleNamespace
from unittest import mock

from test_stage_sandbox import StageTest

import performance


def made(**attrs) -> performance.Performance:
    p = object.__new__(performance.Performance)
    p.track = {"title": "노래"}
    p.song = {"title": "노래"}
    p.hello = {"w": 475, "h": 751}
    p.model = "test/model"
    p.session = None
    p.beats = {"tempo": 60, "duration": 10.0, "beats": [], "downbeats": [], "sections": [0.0], "fps": 1,
               "rms": [], "energy": [], "bass": [], "mid": [], "high": [], "onset": [], "vocal": []}
    p.text = {0: "노래"}
    p.parts = []
    p.lines = [{"n": 0, "t": 1.0, "end": 3.0, "text": "노래", "chars": [1.0, 1.5, 2.0]}]
    p.place = {0: 0}
    p.sections = []
    p.shots = {}
    p.pieces = {}
    p.whole = True
    p.sung = None
    p.at, p.since = 0.0, None
    p.heard = asyncio.Event()
    p.heard.set()
    p.seen = asyncio.Event()
    p.seen.set()
    p.media_tasks = set()
    p.media_seen = 0
    p.__dict__.update(attrs)
    return p


class Screen:
    def __init__(self):
        self.screen = {}
        self.got = []

    async def send(self, msg: dict) -> None:
        self.got.append(msg)


class WindowTest(StageTest):
    def test_a_line_without_timing_has_no_window(self) -> None:
        self.assertIsNone(made(place={})._media_window(0))

    def test_window_follows_the_line(self) -> None:
        start, end = made()._media_window(0)
        self.assertAlmostEqual(start, 0.45)
        self.assertAlmostEqual(end, 4.2)


class ShowMediaTest(StageTest):
    def test_a_ready_asset_is_sent_within_the_line_window(self) -> None:
        p = made()
        session = Screen()
        p.session = session
        asset = SimpleNamespace(key="pic-abc.webp", kind="picture")
        beat = SimpleNamespace(line=0, kind="picture")
        with mock.patch.object(performance.song_media, "collect", return_value=asset) as collect, \
                mock.patch.object(performance.song_media, "choose_place", return_value="0.5 0.1 0.4 0.3") as place, \
                mock.patch.object(performance.song_media, "build_cue", return_value='<cue id="m1"></cue>') as build:
            asyncio.run(p._show_media(beat, "m1"))
        collect.assert_called_once_with(beat, 60.0)
        place.assert_called_once_with(beat, "0.06 0.08 0.88 0.34", p.hello)
        build.assert_called_once_with(beat, asset, start=0.45, until=4.2, place="0.5 0.1 0.4 0.3", cue_id="m1", layer="info")
        self.assertEqual(session.got, [{"type": "cue", "stream": "song", "seq": 0, "xml": '<cue id="m1"></cue>'}])
        self.assertIn("m1", session.screen)

    def test_a_velody_prop_is_anchored_to_her_section_and_sent_in_front(self) -> None:
        p = made(sections=[{"lines": [1]}, {"lines": [0]}], shots={"s1": {"place": "0.3 0.62 0.4 0.3"}})
        session = Screen()
        p.session = session
        asset = SimpleNamespace(key="prop-abc.webp", kind="picture")
        beat = SimpleNamespace(line=0, kind="picture", on="velody")
        with mock.patch.object(performance.song_media, "collect", return_value=asset), \
                mock.patch.object(performance.song_media, "choose_place", return_value="0.3 0.62 0.4 0.3") as place, \
                mock.patch.object(performance.song_media, "build_cue", return_value='<cue id="m1"></cue>') as build:
            asyncio.run(p._show_media(beat, "m1"))
        place.assert_called_once_with(beat, "0.06 0.08 0.88 0.34", p.hello, anchor="0.3 0.62 0.4 0.3")
        build.assert_called_once_with(beat, asset, start=0.45, until=4.2, place="0.3 0.62 0.4 0.3",
                                      cue_id="m1", layer="front")
        self.assertEqual(session.got, [{"type": "cue", "stream": "song", "seq": 0, "xml": '<cue id="m1"></cue>'}])

    def test_a_missing_asset_is_skipped(self) -> None:
        p = made()
        session = Screen()
        p.session = session
        beat = SimpleNamespace(line=0, kind="photo")
        with mock.patch.object(performance.song_media, "collect", return_value=None):
            asyncio.run(p._show_media(beat, "m1"))
        self.assertEqual(session.got, [])

    def test_an_asset_after_its_line_passed_is_skipped(self) -> None:
        p = made(at=4.0)
        session = Screen()
        p.session = session
        beat = SimpleNamespace(line=0, kind="photo")
        with mock.patch.object(performance.song_media, "collect", return_value=object()), \
                mock.patch.object(performance.song_media, "choose_place") as place, \
                mock.patch.object(performance.song_media, "build_cue") as build:
            asyncio.run(p._show_media(beat, "m1"))
        place.assert_not_called()
        build.assert_not_called()
        self.assertEqual(session.got, [])

    def test_a_line_that_never_gets_timing_ends_the_wait(self) -> None:
        p = made(place={})
        session = Screen()
        p.session = session
        beat = SimpleNamespace(line=0, kind="photo")
        with mock.patch.object(performance.song_media, "collect", return_value=object()):
            asyncio.run(p._show_media(beat, "m1"))
        self.assertEqual(session.got, [])

    def test_a_failing_asset_never_breaks_the_song(self) -> None:
        p = made()
        session = Screen()
        p.session = session
        beat = SimpleNamespace(line=0, kind="picture")
        with mock.patch.object(performance.song_media, "collect", side_effect=RuntimeError("no painter")):
            asyncio.run(p._show_media(beat, "m1"))
        self.assertEqual(session.got, [])

    def test_collection_waits_longer_for_films_and_solids(self) -> None:
        for kind, timeout in (("picture", 60.0), ("film", 120.0), ("solid", 120.0)):
            with self.subTest(kind=kind):
                p = made()
                p.session = Screen()
                beat = SimpleNamespace(line=0, kind=kind)
                with mock.patch.object(performance.song_media, "collect", return_value=None) as collect:
                    asyncio.run(p._show_media(beat, "m1"))
                collect.assert_called_once_with(beat, timeout)

    def test_an_asset_ready_before_the_stage_waits_for_the_page(self) -> None:
        p = made(seen=asyncio.Event())
        asset = SimpleNamespace(key="pic-abc.webp", kind="picture")
        beat = SimpleNamespace(line=0, kind="picture")
        session = Screen()
        told = mock.AsyncMock(wraps=p._tell)

        async def run():
            with mock.patch.object(performance.song_media, "collect", return_value=asset) as collect, \
                    mock.patch.object(performance.song_media, "choose_place", return_value="0.5 0.1 0.4 0.3"), \
                    mock.patch.object(performance.song_media, "build_cue", return_value='<cue id="m1"></cue>') as build, \
                    mock.patch.object(p, "_tell", told):
                task = asyncio.create_task(p._show_media(beat, "m1"))
                for _ in range(200):
                    if collect.called:
                        break
                    await asyncio.sleep(0.005)
                self.assertTrue(collect.called)
                await asyncio.sleep(0.02)
                self.assertFalse(task.done())
                told.assert_not_awaited()
                p.at = 1.0
                p.session = session
                p.seen.set()
                await asyncio.wait_for(task, 2.0)
            return build

        build = asyncio.run(run())
        build.assert_called_once_with(beat, asset, start=1.05, until=4.2, place="0.5 0.1 0.4 0.3", cue_id="m1", layer="info")
        told.assert_awaited_once_with('<cue id="m1"></cue>')
        self.assertEqual(session.got, [{"type": "cue", "stream": "song", "seq": 0, "xml": '<cue id="m1"></cue>'}])
        self.assertIn("m1", session.screen)

    def test_a_line_that_passes_while_waiting_for_the_page_is_skipped(self) -> None:
        p = made(seen=asyncio.Event())
        asset = SimpleNamespace(key="pic-abc.webp", kind="picture")
        beat = SimpleNamespace(line=0, kind="picture")
        session = Screen()
        told = mock.AsyncMock(wraps=p._tell)

        async def run():
            with mock.patch.object(performance.song_media, "collect", return_value=asset) as collect, \
                    mock.patch.object(performance.song_media, "choose_place") as place, \
                    mock.patch.object(performance.song_media, "build_cue") as build, \
                    mock.patch.object(p, "_tell", told):
                task = asyncio.create_task(p._show_media(beat, "m1"))
                for _ in range(200):
                    if collect.called:
                        break
                    await asyncio.sleep(0.005)
                self.assertTrue(collect.called)
                await asyncio.sleep(0.02)
                self.assertFalse(task.done())
                p.at = 4.0
                p.session = session
                p.seen.set()
                await asyncio.wait_for(task, 2.0)
            place.assert_not_called()
            build.assert_not_called()

        asyncio.run(run())
        told.assert_not_awaited()
        self.assertEqual(session.got, [])

    def test_an_asset_with_no_page_is_left_out(self) -> None:
        p = made(seen=asyncio.Event())
        beat = SimpleNamespace(line=0, kind="picture")
        told = mock.AsyncMock(wraps=p._tell)
        with mock.patch.object(performance, "PAGE_WAIT", 0.01), \
                mock.patch.object(performance.song_media, "collect", return_value=SimpleNamespace(key="x", kind="picture")), \
                mock.patch.object(performance.song_media, "build_cue") as build, \
                mock.patch.object(p, "_tell", told):
            asyncio.run(p._show_media(beat, "m1"))
        build.assert_not_called()
        told.assert_not_awaited()


class MediaPlanTest(StageTest):
    def test_without_lyrics_nothing_is_planned(self) -> None:
        p = made(text={})
        with mock.patch.object(performance.song_prompts, "media_prompt") as prompt:
            asyncio.run(p._media())
        prompt.assert_not_called()

    def test_at_most_sixteen_beats_are_taken_and_each_is_its_own_task(self) -> None:
        p = made()
        spawned = []

        async def directions(name, prompt, model):
            for _ in range(18):
                yield '<cue op="media" line="0"/>'

        async def show(beat, cue_id):
            spawned.append(cue_id)

        p._directions = directions
        p._show_media = show
        beats = [SimpleNamespace(line=0) for _ in range(18)]

        async def run():
            await p._media()
            await asyncio.gather(*list(p.media_tasks), return_exceptions=True)

        with mock.patch.object(performance.song_prompts, "media_prompt", return_value="plan") as prompt, \
                mock.patch.object(performance.song_media, "parse_beat", side_effect=lambda cue, text: beats.pop(0)) as parse:
            asyncio.run(run())
        prompt.assert_called_once_with(p._brief(), p.text, p.sections, p.hello)
        self.assertEqual(parse.call_count, 18)
        self.assertEqual(p.media_seen, 16)
        self.assertEqual(spawned, [f"m{i}" for i in range(1, 17)])

    def test_a_planner_failure_is_contained(self) -> None:
        p = made()

        async def directions(name, prompt, model):
            raise RuntimeError("planner away")
            yield ""

        p._directions = directions
        with mock.patch.object(performance.song_prompts, "media_prompt", return_value="plan"):
            asyncio.run(p._media())
        self.assertEqual(p.media_seen, 0)


class MediaPromptTest(StageTest):
    def test_untimed_sections_are_skipped_in_the_media_prompt(self) -> None:
        song = {"title": "노래"}
        text = {0: "노래", 1: "다른 줄"}
        sections = [
            {"start": None, "end": None, "energy": None, "lines": [0]},
            {"start": 1.0, "end": 5.0, "energy": 0.5, "lines": [1]},
            {"start": "no", "end": 2.0, "lines": [0]},
            {"lines": [0]},
            "not a section",
        ]
        prompt = performance.song_prompts.media_prompt(song, text, sections, {"w": 475, "h": 751})
        self.assertIsInstance(prompt, str)
        self.assertIn("0: 노래", prompt)
        self.assertIn("section 1: 1.0-5.0 s, energy 0.50", prompt)
        self.assertNotIn("section 0", prompt)
        self.assertNotIn("section 2", prompt)


if __name__ == "__main__":
    unittest.main()
