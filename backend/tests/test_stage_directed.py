"""What the direction of a song never leaves to chance: no dead seconds, and no stain behind the words."""
import asyncio
import re
import unittest
from unittest import mock

from test_stage_performance_media import made
from test_stage_sandbox import StageTest

import cues
import performance


def measured(duration: float, sections: list[float]) -> dict:
    beats = [i * 0.5 for i in range(int(duration * 2))]
    return {"tempo": 120, "duration": duration, "beats": beats, "downbeats": list(range(0, len(beats), 4)), "sections": sections, "fps": 1, "energy": []}


class SilenceTest(StageTest):
    def test_something_happens_every_few_bars_while_nobody_sings(self) -> None:
        line = {"n": 0, "t": 40.0, "end": 43.0, "text": "노래", "chars": [40.0, 41.0]}
        p = made(beats=measured(90.0, [0.0, 60.0]), lines=[line], sections=[{"start": 0.0, "end": 60.0, "lines": [0]}, {"start": 60.0, "end": 90.0, "lines": []}])
        at = p._silences()
        full = sorted([0.0, *at, p._appears(0), p._leaves(0), 60.0, 90.0])
        self.assertLessEqual(max(b - a for a, b in zip(full, full[1:])), 1.5 * performance.SILENT_S + 0.01)
        self.assertFalse([t for t in at if p._appears(0) <= t <= p._leaves(0)])
        self.assertTrue(all(t % 2 == 0 for t in at), at)  # on the first beat of a bar

    def test_a_song_that_is_sung_through_is_left_alone(self) -> None:
        lines = [{"n": n, "t": 4.0 * n, "end": 4.0 * n + 3.5, "text": "노래", "chars": [4.0 * n, 4.0 * n + 3]} for n in range(5)]
        p = made(beats=measured(20.0, [0.0]), text={n: "노래" for n in range(5)}, lines=lines, place={n: n for n in range(5)}, sections=[{"start": 0.0, "end": 20.0, "lines": list(range(5))}])
        self.assertEqual(p._silences(), [])


class ShadeTest(StageTest):
    def test_the_shade_behind_a_line_has_no_side_edges(self) -> None:
        p = made(sections=[{"start": 0.0, "end": 10.0, "lines": [0]}], scene='<cue op="scene" id="scene" ink="#ffffff" palette="#101030 #ff0000"></cue>', korean={}, opening="")
        piece = performance.Piece("l", 0)
        piece.shot, piece.at = p._shot(piece), "t:0.45"
        shade = p._shade(piece)
        x, _, w, _ = cues.box(cues.attr(shade, "place"))
        self.assertEqual((x, w), (0.0, 1.0))
        self.assertNotIn("radialGradient", shade)
        self.assertEqual([float(v) for v in re.findall(r'stop-opacity="([\d.]+)"', shade)][::6], [0.0, 0.0])

    def test_the_shade_comes_with_its_line_and_not_when_it_is_sent(self) -> None:
        p = made(sections=[{"start": 0.0, "end": 10.0, "lines": [0]}], scene="", korean={}, opening="")
        piece = performance.Piece("l", 0)
        piece.shot = p._shot(piece)
        self.assertEqual(cues.attr(p._shade(piece), "at"), f"t:{p._appears(0):.2f}")


class PartingTest(StageTest):
    def test_a_line_that_another_one_follows_clears_the_picture_for_it(self) -> None:
        lines = [{"n": n, "t": t, "end": t + 2.0, "text": "노래", "chars": [t, t + 1.0]} for n, t in enumerate((1.0, 4.0, 20.0))]
        p = made(lines=lines, place={0: 0, 1: 1, 2: 2}, text=dict.fromkeys(range(3), "노래"), korean={}, scene="")
        out = []
        for n in range(3):
            piece = performance.Piece("l", n)
            piece.shot = p._shot(piece)
            out.append(cues.attr(p._dress(piece, '<cue layer="letters" out="shatter">노래</cue>'), "out"))
        self.assertEqual(["still clear:1", "shatter", "shatter"], out)


if __name__ == "__main__":
    unittest.main()


class WorldTest(StageTest):
    SCENE = '<cue id="scene" op="scene" ink="#fff" bg="#000"></cue>'
    WORDED = '<cue id="world" op="scene" layer="text" place="0.1 0.6 0.8 0.3"><style>.w{color:red}</style><div class="w">얄미워도 살짝</div></cue>'
    PLAIN = '<cue id="world" op="scene" layer="text"><style>.w{color:red}</style><div class="w">♪</div></cue>'

    def written(self, *answers: list[str]) -> tuple[performance.Piece, int]:
        """What a section shows when its hand writes one answer after the other."""
        piece, asked = performance.Piece("s", 0), 0

        async def hand(*_):
            for cue in answers[asked]:
                yield cue

        async def flow():
            nonlocal asked
            p = performance.Performance({"id": "x" * 11, "title": "", "artist": "", "lyrics": []}, {"w": 475, "h": 751}, "m")
            p.sections = [{"n": 0, "start": 0.0, "end": 30.0, "lines": []}]
            with mock.patch.object(p, "_written", hand):
                while not piece.written:
                    await p._write_world(piece, 20, "m")
                    asked += 1

        with mock.patch.object(performance.song_concept.Concept, "_find", mock.AsyncMock()), mock.patch.object(performance.song_prompts, "world_prompt", return_value=""):
            asyncio.run(asyncio.wait_for(flow(), 5))
        return piece, asked

    def test_no_words_stand_in_the_world(self) -> None:
        """Real model, 2026-12-23: the world of 네모네모 was all of its lyrics, and they stood under the coming lines for half a minute."""
        piece, asked = self.written([self.SCENE, self.WORDED], [self.SCENE, self.PLAIN])
        self.assertEqual((asked, [performance.words(c) for c in piece.cues]), (2, ["", "♪"]))
        self.assertEqual([performance.attr(piece.cues[1], n) for n in ("op", "layer", "place")], ["add", "back", "full"], "it is behind everything")

    def test_a_section_has_one_world_whatever_its_hand_calls_it(self) -> None:
        """Real model, 2026-12-23: the first line as "world2" and a card "chat" stood on the screen until the song was over."""
        body = '<cue id="velody" op="velody" mood="happy"></cue>'
        for name in ("world2", "chat"):
            more = [self.WORDED.replace('id="world"', f'id="{name}"'), self.PLAIN.replace('id="world"', f'id="{name}"')]
            piece, asked = self.written([self.SCENE, body, self.PLAIN, *more])
            self.assertEqual((asked, [performance.attr(c, "id") for c in piece.cues]), (1, ["scene", "velody", "world"]))
            piece, asked = self.written([self.SCENE, *more])
            self.assertEqual((asked, [performance.attr(c, "id") for c in piece.cues]), (1, ["scene", "world"]), "a wrong name is no reason to have none")

    def test_words_in_the_light_are_left_out_and_the_light_stays(self) -> None:
        piece, _ = self.written([self.SCENE.replace("></cue>", "><p>얄미워도 살짝</p></cue>"), self.PLAIN])
        self.assertEqual([performance.words(c) for c in piece.cues], ["", "♪"])
        self.assertEqual(performance.attr(piece.cues[0], "ink"), "#fff")

    def test_the_light_changes_without_a_world_when_it_comes_with_words_again(self) -> None:
        piece, asked = self.written([self.SCENE, self.WORDED], [self.SCENE, self.WORDED])
        self.assertEqual((asked, piece.cues), (2, [self.SCENE]))
