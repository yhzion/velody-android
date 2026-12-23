"""The space of a song: what is read of a description, how scenes hang together, and how it reaches the page. tools/stage/taketest.mjs asks the camera."""
import asyncio
import json
import unittest
from unittest import mock

from test_stage_late_lyrics import LENGTH, SYNCED, WORDS, LateCase, checked, settle

import performance
import song_space

SCENE = """IDEA: a well is the inside of a bell
MOVE: glide
SKY: top #0b1e22 low #1f5558 stars 0.2
LIGHT: #a9e2da from 290 height 28 strong 1.2 fill 0.4
MATTER stone: marble #0b1e22 shine 0.9
MATTER brass: metal #4f8478
MATTER drop: glass #b3121f glow 1
GROUND: stone wet 0.8
BOARD: stone
FORM bell: post brass 0 0 0 .2 3 .2; bell brass 0 3 0 4 3 4
FORM lamp: post brass 0 0 0 .1 3 .1; ball drop 0 3 0 .4 .4 .4
SET: bell one; lamp both every 6 toppling L2
WORDS: stand, hang
SHE: push L2"""
JOURNEY = """A RULE: x\nB RULE: y\nCHOSEN: B, it is bolder
RULE: what is dropped rises
WORLD: a foundry
COLOURS: S0-S0 #0b1e22 #3a8580; S1-S1 #120d0a #b8641e; it turns when the bell falls
S0: SEEN a TURNS OUT b | LINE 1 | HERO bell | SHE pushes | LINK into BELL: its mouth is a hall
S1: SEEN c TURNS OUT d | LINE 2 | HERO well | SHE waits"""
PARTS = [{"t": 0.0, "end": 30.0, "hook": False, "energy": 0.4, "lines": [0, 1, 2]}, {"t": 30.0, "end": 60.0, "hook": True, "energy": 0.9, "lines": [3]}]
PALETTE = ["#101418", "#2a3a44", "#8a5a3a", "#d8c8a8", "#f4f1ea"]


class DescriptionTest(unittest.TestCase):
    def scene(self, text: str = SCENE) -> dict:
        return song_space.whole(song_space.read_scene(text), "#f4f1ea", PALETTE)

    def test_a_bad_line_costs_only_itself(self) -> None:
        good, spoilt = self.scene(), self.scene(SCENE.replace("LIGHT: #a9e2da", "LIGHT: moon") + "\nFORM: nonsense\nSET: ghost one\nL9: dance wildly")
        self.assertEqual(good["forms"], spoilt["forms"])
        self.assertEqual(good["set"], spoilt["set"])
        self.assertTrue(spoilt["light"]["color"])
        self.assertIsNone(self.scene("I am sorry, I can not do that."))
        self.assertEqual(([{"act": "push", "at": 2}], "toppling", 2), (good["she"], good["set"][1]["moves"], good["set"][1]["at"]))

    def test_every_link_has_its_thing_whatever_was_written(self) -> None:
        for kind in song_space.LINKS:
            told = [{"link": kind, "thing": "nobody-has-built-it", "told": "a"}, {"link": None, "thing": "", "told": "b"}]
            first, second = song_space.chain([], list(zip(PARTS, told, [self.scene(), self.scene()])))
            there, name = (first, first["thing"]) if kind in ("into", "onto") else (second, second["entry"])
            if kind in ("under", "tilt"):
                self.assertEqual((None, None), (first["thing"], second["entry"]))
                continue
            self.assertIn(name, there["forms"], kind)
            self.assertNotIn(name, [q["form"] for q in there["set"]], "it stands there once")
            self.assertEqual(kind in ("into", "out"), any(p["kind"] == "hole" for p in there["forms"][name]))

    def test_a_floor_mirrors_only_now_and_then(self) -> None:
        def scene(wet: float, kind: str = "marble", link: str = "into") -> dict:
            return {"ground": {"matter": "a", "wet": wet}, "matters": {"a": {"kind": kind, "color": "#101010", "glow": 0, "shine": 0.9}}, "link": link}
        for one, before, stays in ((scene(0.9), [], True), (scene(0.9), [0.9], False), (scene(0.4), [], False), (scene(0.9, "water"), [0.9], True), (scene(0.9, link="under"), [0.9], True)):
            song_space._dry(one, before)
            self.assertEqual(stays, one["ground"]["wet"] > 0, (one, before))

    def test_a_long_chapter_turns_at_a_hook_into_another_hue_of_the_song(self) -> None:
        journey = {"scenes": [{"chapter": ("#050507", "#202552")} for _ in range(8)]}
        scenes = [{"hook": k in (1, 4, 7)} for k in range(8)]
        song_space.turn(journey, scenes, ["#050507", "#e8e8e8", "#0f1a7a", "#c62828"])
        light = [int(s["chapter"][1][1:3], 16) > int(s["chapter"][1][5:7], 16) for s in journey["scenes"]]
        self.assertEqual(light, [False] * 4 + [True] * 4)

    def test_a_chapter_has_one_colour_but_for_one_small_thing(self) -> None:
        told = {"link": None, "thing": "", "told": "", "chapter": ("#120d0a", "#b8641e")}
        made = song_space.chain([], [(PARTS[0], told, self.scene())])[0]
        warm = [c for c in (made["sky"]["low"], made["light"]["color"], *(m["color"] for m in made["matters"].values())) if song_space._apart(song_space._hls(c)[0], 0.08) < 0.1]
        self.assertGreaterEqual(len(warm), 4)
        self.assertEqual("#b3121f", made["matters"]["drop"]["color"], "the smallest thing keeps its own")

    def test_links_need_a_rest_where_the_world_turns(self) -> None:
        text = {n: f"line {n}" for n in range(4)}
        sections = [{"start": 0.0, "end": 30.0, "energy": 0.4, "lines": [0, 1]}, {"start": 30.0, "end": 60.0, "energy": 0.9, "lines": [2, 3]}]
        for last, turns in ((29.5, False), (24.0, True)):
            lyrics = [{"n": 0, "t": 5.0, "end": 8.0}, {"n": 1, "t": 20.0, "end": last}, {"n": 2, "t": 30.2, "end": 40.0}, {"n": 3, "t": 41.0, "end": 57.0}]
            self.assertEqual(turns, "tilt" in song_space.scenes_of(sections, text, lyrics)[0]["links"], last)

    def test_by_rule_there_is_always_a_space_and_never_the_same_for_two_songs(self) -> None:
        made = []
        for title in ("하나", "둘", "셋"):
            for scenes in ([PARTS[0]], PARTS, [dict(PARTS[k % 2], t=k * 30.0, end=k * 30.0 + 30) for k in range(9)]):
                journey, plans = song_space.by_rule({"title": title, "artist": "x"}, scenes, {}, None, {0: "la la"})
                out = song_space.chain([], list(zip(scenes, journey["scenes"], plans)))
                self.assertEqual(len(scenes), len(out))
                self.assertTrue(all(any(q["how"] == "one" for q in s["set"]) for s in out))
            made.append(json.dumps(out))
        self.assertEqual(3, len(set(made)))


class EnteringTest(LateCase):
    """What a model writes later enters ahead of the camera."""

    def scenes(self, page) -> list[list[tuple]]:
        return [[(s["t"], s["told"][:6]) for s in m["scenes"]] for m in page.space()]

    def test_it_begins_by_rule_and_what_is_written_enters_ahead_of_the_camera_only(self) -> None:
        writing = asyncio.Event()
        beats = {"tempo": 120, "beats": [0.0], "downbeats": [0], "downbeatPhase": 0, "sections": [0.0, 30.0], "duration": float(LENGTH), "fps": 1,
                 **{k: [0.3] * 30 + [0.9] * 30 for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}

        async def described(*args, first=0, **more):
            await writing.wait()
            journey = song_space.read_journey(JOURNEY, [{"links": song_space.LINKS}] * 2)
            yield journey, {k: song_space.whole(song_space.read_scene(SCENE), "#f4f1ea", PALETTE) for k in range(first, 2)}

        async def story(session, page):
            session.perform(self.track(lyrics=checked(SYNCED)))
            await settle()
            self.assertEqual([[(0.0, ""), (30.0, "")]], self.scenes(page)[-1:])
            before, lines = page.space()[-1]["scenes"][0], page.lines()
            performance.clock(session, {"id": "song", "t": 10.0, "playing": True})
            writing.set()
            await settle()
            await asyncio.sleep(0.05)
            await settle()
            self.assertEqual([(0.0, ""), (30.0, "SEEN c")], self.scenes(page)[-1])
            self.assertEqual(before, page.space()[-1]["scenes"][0], "where the camera is nothing changes")
            self.assertEqual(page.lines(), lines, "and no line is sent again")

        async def hear(audio, lines, partial=False, transcribe=True):
            yield {"beats": beats}
            yield {"lines": [{"n": n, "t": l["t_ms"] / 1000, "end": l["t_ms"] / 1000 + 3, "text": l["text"], "chars": [l["t_ms"] / 1000]} for n, l in enumerate(SYNCED)], "match": 0.5, "order": 1.6, "fits": True, "took": 1.0}
        with mock.patch.object(performance.song_space, "described", described), mock.patch("test_stage_late_lyrics.Ear.hear", lambda self, *a, **k: hear(*a, **k)):
            self.play(story)

    def test_a_page_that_comes_back_gets_the_whole_song_in_one_message(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics=checked(SYNCED)))
            while len(page.lines()) < len(WORDS):  # their letters are cut in a thread
                await settle()
            again = type(page)()
            session.pages = [again]
            await session.arrive(again, {**session.hello, "have": {}})
            self.assertEqual(1, len(again.space()))
            self.assertEqual(again.space()[0]["scenes"], page.space()[-1]["scenes"])
            self.assertEqual(sorted(again.lines()), sorted(WORDS))
        self.play(story)


if __name__ == "__main__":
    unittest.main()
