"""What the direction of a song never leaves to chance: no dead seconds, and no stain behind the words."""
import re
import unittest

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


if __name__ == "__main__":
    unittest.main()
