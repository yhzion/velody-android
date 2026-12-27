"""The space of a song: what is read of a description, how scenes hang together, and how it reaches the page. tools/stage/taketest.mjs asks the camera."""
import asyncio
import json
import threading
import unittest
from unittest import mock

from test_stage_late_lyrics import LENGTH, SYNCED, WORDS, LateCase, checked, settle, until

import performance
import song_concept
import song_space
import song_styles
import song_stock as stock
import type_direction

SCENE = """IDEA: a well is the inside of a bell
MOVE: glide
HERO: drum beating L1
SET: umbrella both every 9 distance 5; domino left every 6 distance 4 toppling L2
WORDS: stand, hang
SHE: push L2"""
JOURNEY = """RULE: what is dropped rises
WORLD: a foundry
STUFF: brick, metal, velvet
COLOURS: S0-S0 #0b1e22 #3a8580 #c94a2c; S1-S1 #120d0a #b8641e #4584a1
S0: PLACE bunker | LIGHT fire | HERO drum | WITH siren, banner | IDEA a drum as large as a house, line 1 | SHE on L1 | LINK into drum
S1: PLACE shore | LIGHT moon | HERO lighthouse | WITH umbrella | IDEA a lighthouse looks for her, line 2 | SHE behind L2"""
PARTS = [{"t": 0.0, "end": 30.0, "hook": False, "energy": 0.4, "lines": [0, 1, 2]}, {"t": 30.0, "end": 60.0, "hook": True, "energy": 0.9, "lines": [3]}]
PALETTE = ["#101418", "#2a3a44", "#8a5a3a", "#d8c8a8", "#f4f1ea"]
NIGHT = {"shade": "#0b1e22", "light": "#3a8580", "other": "#c94a2c", "day": False}


def dressed(text: str = SCENE, look: dict = NIGHT, part: int = 0, **more) -> dict:
    """A scene that somebody has written, in its place and light."""
    return song_space.whole({"place": "bunker", "mood": "fire", "hero": {"form": "drum"}, **song_space.read_scene(text), **more}, "#f4f1ea", PALETTE, look, ["brick", "metal", "velvet"], PARTS[part])


class DescriptionTest(unittest.TestCase):
    def test_a_bad_line_costs_only_itself(self) -> None:
        good, spoilt = dressed(), dressed(SCENE.replace("MOVE: glide", "MOVE:") + "\nFORM: nonsense\nSET: ghost one\nL9: dance wildly")
        self.assertEqual((good["forms"], good["set"], good["she"]), (spoilt["forms"], spoilt["set"], spoilt["she"]))
        self.assertEqual("drum", dressed("I am sorry, I can not do that.")["set"][0]["form"], "what nobody wrote stays as it was")
        falls = next(q for q in good["set"] if q["form"] == "domino")
        self.assertEqual(([{"act": "push", "at": 2}], "toppling", 2), (good["she"], falls["moves"], falls["at"]))

    def test_a_form_of_ones_own_can_be_the_hero(self) -> None:
        made = dressed("FORM kite: star accent 0 2 0 2 2 .2; rope dark 0 0 0 .1 2 .1; heart pale 0 2.5 .2 1 1 .1\nHERO: kite floating")
        self.assertEqual(("kite", "one", "floating"), tuple(made["set"][0][k] for k in ("form", "how", "moves")))
        self.assertEqual(3, len(made["forms"]["kite"]))

    def test_every_link_has_its_thing_whatever_was_written(self) -> None:
        for kind in song_space.LINKS:
            for name in ("nobody-has-built-it", "a giant teacup", "keyhole"):
                told = [{"link": kind, "thing": name, "told": "a"}, {"link": None, "thing": "", "told": "b"}]
                first, second = song_space.chain([], list(zip(PARTS, told, [dressed(), dressed()])))
                there, thing = (first, first["thing"]) if kind in ("into", "onto") else (second, second["entry"])
                if kind == "under":
                    self.assertEqual((None, None), (first["thing"], second["entry"]))
                    continue
                self.assertIn(thing, there["forms"], kind)
                self.assertNotIn(thing, [q["form"] for q in there["set"]], "it stands there once")
                self.assertEqual(kind in ("into", "out"), any(p["kind"] == "hole" for p in there["forms"][thing]))

    def test_a_floor_mirrors_only_now_and_then(self) -> None:
        def scene(wet: float, kind: str = "lacquer", link: str = "into") -> dict:
            return {"ground": {"matter": "a", "wet": wet}, "matters": {"a": {"kind": kind, "color": "#101010", "glow": 0, "shine": 0}}, "link": link}
        for one, before, stays in ((scene(0.9), [], True), (scene(0.9), [0.9], False), (scene(0.4), [], False), (scene(0.9, "water"), [0.9], True), (scene(0.9, link="under"), [0.9], True)):
            song_space._dry(one, before)
            self.assertEqual(stays, one["ground"]["wet"] > 0, (one, before))
            self.assertTrue(stays or one["matters"]["a"]["kind"] != "lacquer")

    def test_everything_in_the_store_can_be_built(self) -> None:
        roles = dressed()["matters"].keys()
        for name in stock.THINGS:
            for p in stock.thing(name):
                self.assertIn(p["kind"], (*song_space.PARTS, "hole"), name)
                self.assertTrue(p["kind"] == "hole" or p["matter"] in roles and p.get("leaf", "body") in roles, name)
        for place, q in stock.PLACES.items():
            sets = "; ".join([q["set"], *q["extra"]])
            self.assertEqual(len(sets.split(";")), len(song_space._sets(sets, {})), place)
            self.assertLessEqual({*q["back"].split(), *q["heroes"].split()}, stock.THINGS.keys(), place)
        for name in (*stock.TOPS, *stock.LIVES, *stock.ALONE):
            self.assertIn(name, stock.THINGS)

    def test_a_journey_is_read_with_and_without_the_names_of_its_fields(self) -> None:
        links = [{"links": song_space.LINKS}] * 2
        bare = JOURNEY
        for name in song_space.FIELDS:
            bare = bare.replace(f"{name} ", "")
        for text in (JOURNEY, bare):
            first, second = song_space.read_journey(text, links)["scenes"]
            self.assertEqual(("bunker", "fire", "drum", ["siren", "banner"], "into", "drum", 1), tuple(first[k] for k in ("place", "light", "hero", "with", "link", "thing", "at")))
            self.assertEqual(("shore", "lighthouse", None), (second["place"], second["hero"], second["link"]))
        self.assertIsNone(song_space.read_journey("I am sorry.", links))

    def test_the_chapters_are_those_of_the_video(self) -> None:
        rows = {k: "bright daylight, open sky; colours: #4aa2b5, #e28b35" if k < 5 else "dark, magenta spots; colours: #a01860, #1b2a6b" for k in range(8)}
        scenes = [dict(PARTS[0], t=k * 20.0, end=k * 20.0 + 20) for k in range(8)]
        looks = song_space.looks_of(scenes, {"scenes": rows}, {}, PALETTE, bytes(20))
        for gone in ([0, 1], [len(scenes) - 2, len(scenes) - 1], [0], [2, 3]):  # 2026-12-24, After LIKE: nothing was seen of the scenes of one chapter
            part = {k: "" if k in gone else row for k, row in rows.items()}
            self.assertEqual(len(song_space.looks_of(scenes, {"scenes": part}, {}, PALETTE, bytes(20))), len(scenes))
        self.assertEqual([(0, 4, True), (5, 7, False)], [(a, z, q["day"]) for a, z, q in song_space._spans(looks)])
        self.assertEqual(("#4aa2b5", "#a01860"), (looks[0]["light"], looks[7]["light"]))
        self.assertFalse(any(q["day"] for q in song_space.looks_of(scenes, {"scenes": rows}, {"LETTERS": "matter=neon"}, PALETTE, bytes(20))), "letters of light need the night")

    def test_letters_stand_out_from_what_is_behind_them_in_every_light(self) -> None:
        for name, light in stock.LIGHTS.items():
            for ink in ("#f4f1ea", "#14100e", "#8c1d2b"):
                made = song_space.whole({"place": "street", "mood": name, "hero": {"form": "car"}}, ink, PALETTE, {**NIGHT, "day": light["day"]}, ["brick", "metal", "velvet"], PARTS[1])
                a, b = sorted(song_space.light_of(c) for c in (made["ink"], made["sky"]["low"]))
                self.assertGreater((b + 0.05) / (a + 0.05), 3, f"{ink} in {name}")

    def test_links_need_a_rest_where_the_world_turns(self) -> None:
        text = {n: f"line {n}" for n in range(4)}
        sections = [{"start": 0.0, "end": 30.0, "energy": 0.4, "lines": [0, 1]}, {"start": 30.0, "end": 60.0, "energy": 0.9, "lines": [2, 3]}]
        for last, turns in ((29.5, False), (24.0, True)):
            lyrics = [{"n": 0, "t": 5.0, "end": 8.0}, {"n": 1, "t": 20.0, "end": last}, {"n": 2, "t": 30.2, "end": 40.0}, {"n": 3, "t": 41.0, "end": 57.0}]
            self.assertEqual(turns, "under" in song_space.scenes_of(sections, text, lyrics)[0]["links"], last)

    def test_a_short_scene_has_no_two_openings(self) -> None:
        scenes = [dict(PARTS[0], t=0.0, end=20.0), dict(PARTS[0], t=20.0, end=32.0), dict(PARTS[0], t=32.0, end=60.0)]
        for before, wanted in (("onto", "under"), ("under", "lift")):
            links = [{"link": k, "thing": "door"} for k in (before, "out", "into", None)]
            song_space._turned(links, [NIGHT] * 4, [scenes[0], *scenes])
            self.assertEqual([before, wanted, "into", None], [q["link"] for q in links])
        links = [{"link": k, "thing": "door"} for k in ("out", "into", None)]
        song_space._turned(links, [NIGHT] * 3, [scenes[0], scenes[2], scenes[0]])
        self.assertEqual("out", links[0]["link"], "a long one has room")

    def test_by_rule_there_is_always_a_space_and_never_the_same_for_two_songs(self) -> None:
        made = []
        for title in ("하나", "둘", "셋"):
            for scenes in ([PARTS[0]], PARTS, [dict(PARTS[k % 2], t=k * 30.0, end=k * 30.0 + 30) for k in range(9)]):
                journey, plans = song_space.by_rule({"title": title, "artist": "x"}, scenes, {}, None, {0: "la la"})
                out = song_space.chain([], list(zip(scenes, journey["scenes"], plans)))
                self.assertEqual(len(scenes), len(out))
                self.assertTrue(all(any(q["how"] == "one" for q in s["set"]) for s in out))
                self.assertFalse([k for k in range(1, len(plans)) if (plans[k]["place"], plans[k]["mood"]) == (plans[k - 1]["place"], plans[k - 1]["mood"])], "no two that follow each other are alike")
                self.assertEqual(len(plans), len({p["set"][0]["form"] for p in plans}), "every scene is about something else")
            made.append(json.dumps(out))
        self.assertEqual(3, len(set(made)))


class EnteringTest(LateCase):
    """What a model writes later enters ahead of the camera."""

    def scenes(self, page) -> list[list[tuple]]:
        return [[(s["t"], s["told"][:6]) for s in m["scenes"]] for m in page.space()]

    async def told(self) -> None:
        """Until the page has every line as the song has it now: on a busy machine the letters alone take half a second."""
        song = performance._known["song"]
        await until(lambda: not song.telling.locked() and all(song.told.get(name, "") == cue for name, cue in song._cues().items()))

    def test_it_begins_by_rule_and_what_is_written_enters_ahead_of_the_camera_only(self) -> None:
        keeps, changes = [], []  # styles whose words keep the usual typeface, and those that bring another: faces() reads them from the STYLE of the sheet
        for name, style in song_styles.STYLES.items():
            (keeps if type_direction.faces(f"{name}: {style.hand}") == type_direction.USUAL else changes).append(name)
        beats = {"tempo": 120, "beats": [0.0], "downbeats": [0], "downbeatPhase": 0, "sections": [0.0, 30.0], "duration": float(LENGTH), "fps": 1,
                 **{k: [0.3] * 30 + [0.9] * 30 for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}

        async def hear(audio, lines, partial=False, transcribe=True, agreed=False, settle=False):
            yield {"beats": beats}
            yield {"lines": [{"n": n, "t": l["t_ms"] / 1000, "end": l["t_ms"] / 1000 + 3, "text": l["text"], "chars": [l["t_ms"] / 1000]} for n, l in enumerate(SYNCED)], "match": 0.5, "order": 1.6, "fits": True, "took": 1.0}

        for name in (keeps[0], changes[0]):
            writing, looked = asyncio.Event(), threading.Event()

            async def described(*args, first=0, writing=writing, **more):
                await writing.wait()
                journey = song_space.read_journey(JOURNEY, [{"links": song_space.LINKS}] * 2)
                yield journey, {k: dressed(part=k) for k in range(first, 2)}

            async def story(session, page, writing=writing, looked=looked):
                session.perform(self.track(lyrics=checked(SYNCED)))
                await until(lambda: len(page.lines()) == len(SYNCED))
                await self.told()
                looked.set()  # only now is it known that there are no pictures, and with it the hand and its typeface
                await until(lambda: self.scenes(page)[-1:] == [[(0.0, ""), (30.0, "")]])
                await performance._known["song"].concept.known.wait()  # with it the lines may change once more
                await settle()
                await self.told()
                self.assertEqual([[(0.0, ""), (30.0, "")]], self.scenes(page)[-1:])
                before, lines = page.space()[-1]["scenes"][0], page.lines()
                performance.clock(session, {"id": "song", "t": 10.0, "playing": True})
                writing.set()
                await until(lambda: self.scenes(page)[-1] == [(0.0, ""), (30.0, "PLACE ")])
                await settle()
                await self.told()
                self.assertEqual([(0.0, ""), (30.0, "PLACE ")], self.scenes(page)[-1])
                self.assertEqual(before, page.space()[-1]["scenes"][0], "where the camera is nothing changes")
                self.assertEqual(page.lines(), lines, "and no line is sent again")

            with self.subTest(style=name), mock.patch.object(song_styles, "choose", lambda *a, name=name: name), \
                    mock.patch.object(performance.song_space, "described", described), \
                    mock.patch.object(song_concept, "look_up", lambda track, looked=looked: looked.wait(5) and song_concept.Evidence()), \
                    mock.patch("test_stage_late_lyrics.Ear.hear", lambda self, *a, **k: hear(*a, **k)):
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
