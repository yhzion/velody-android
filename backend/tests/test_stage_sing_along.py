"""She holds the microphone out to him near the end of a song: what a model chooses is done only where the measurements of the song have room for it."""
import asyncio
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest

import model_choice
import models
import performance
import sing_along
import songs

BEAT = 0.5
WORDS = "소리 질러 봐"
CHOICE = {"sing": True, "line": 20, "words": WORDS, "call": "다 같이!", "ear": "안 들려!", "praise": "최고다!", "times": 2, "why": ""}
ANSWER = f"KNOWN: {WORDS}\nMOOD: a party\nSING: yes\nLINE: 20\nWORDS: {WORDS}\nCALL: 다 같이!\nEAR: 안 들려!\nPRAISE: 최고다!\nTIMES: 2\nWHY: its hook"


def line(n, t, text=WORDS, each=0.2):
    letters = text.replace(" ", "")
    chars = [round(t + each * i, 3) for i in range(len(letters))]
    return {"n": n, "t": t, "text": text, "chars": chars, "end": chars[-1] + 0.4}


def song(late=((20, 80.0), (21, 84.0)), quiet=(), silent=()):
    """120 s at 120 BPM; verses, and the hook at the given moments. `quiet`, `silent`: spans without energy, without a voice."""
    lines = [line(n, 4.0 * n + 2, f"조용한 절의 노랫말 {n}번") for n in range(18)] + [line(n, t) for n, t in late]
    fps, count = 10, 1200
    level = [0.4 if i < 700 else 0.8 for i in range(count)]
    vocal = [0.6] * count
    for spans, values, low in ((quiet, level, 0.2), (silent, vocal, 0.0)):
        for a, z in spans:
            values[int(a * fps):int(z * fps)] = [low] * (int(z * fps) - int(a * fps))
    beats = {"tempo": 120.0, "beats": [i * BEAT for i in range(240)], "fps": fps, "energy": level, "vocal": vocal, "sections": [0.0, 35.0, 70.0], "duration": 120.0}
    return lines, beats


class PlanTest(unittest.TestCase):
    def test_she_asks_twice_when_the_song_sings_it_twice(self):
        moment = sing_along.fit(CHOICE, *song())
        self.assertEqual([s["do"] for s in moment["steps"]], ["front", "call", "out", "ear", "out", "joy", "back"])
        self.assertEqual([t["n"] for t in moment["turns"]], [20, 21])
        self.assertEqual([c["text"] for c in moment["calls"]], ["다 같이!", "안 들려!", "최고다!"])

    def test_everything_begins_on_a_beat_and_nothing_is_called_over_a_word(self):
        lines, beats = song(late=((20, 80.3), (21, 84.1), (22, 86.0)))
        moment = sing_along.fit(CHOICE, lines, beats)
        for at in [s["t"] for s in moment["steps"]] + [c["t"] for c in moment["calls"]]:
            self.assertLess(min(abs(at - b) for b in beats["beats"]), 0.001, at)
        for call in moment["calls"]:
            for l in lines:
                self.assertFalse(call["t"] < l["chars"][-1] + 0.25 and call["end"] > l["t"] + 0.05, (call, l["n"]))
        times = [s["t"] for s in moment["steps"]]
        self.assertEqual(times, sorted(times))

    def test_what_the_song_has_no_room_for_is_dropped(self):
        for why, choice, (lines, beats) in (
                ("she has made up the line", {**CHOICE, "words": "없는 노랫말"}, song()),
                ("there is no such line", {**CHOICE, "line": 99}, song()),
                ("it comes too early", CHOICE, song(late=((20, 74.5),))),
                ("it is quiet there", CHOICE, song(quiet=((74, 95),))),
                ("nobody sings there", CHOICE, song(silent=((79, 90),))),
                ("the line before it ends right there", CHOICE, self.crowded()),
                ("her call is a word of the line", {**CHOICE, "call": "소리!"}, song()),
                ("she does not want to", {"sing": False}, song()),
                ("nobody has answered", None, song())):
            self.assertIsNone(sing_along.fit(choice, lines, beats), why)
        lines, beats = song()
        self.assertIsNone(sing_along.fit(CHOICE, lines, {**beats, "beats": []}), "a song without beats")
        self.assertIsNone(sing_along.fit(CHOICE, lines, {k: v for k, v in beats.items() if k != "energy"}), "nor measured")

    @staticmethod
    def crowded():
        lines, beats = song()
        return [*lines[:-2], line(18, 78.6, "쉬지 않고 이어지는 말", 0.15), lines[-2]], beats

    def test_a_call_that_does_not_fit_is_left_out_and_the_rest_stays(self):
        lines, beats = song(late=((20, 80.0),))
        lines.append(line(21, 81.4, "바로 이어지는 다음 줄", 0.4))
        moment = sing_along.fit({**CHOICE, "times": 1}, lines, beats)
        self.assertEqual([c["text"] for c in moment["calls"]], ["다 같이!"])

    def test_a_part_of_a_line_and_what_others_call_in_brackets(self):
        lines, beats = song(late=((20, 80.0),))
        lines[-1] = line(20, 80.0, "모두 다 (소리 질러 봐)")
        lines.append(line(21, 82.5, "(예 예 예)"))
        moment = sing_along.fit({**CHOICE, "call": "자!", "times": 1}, lines, beats)
        self.assertIsNone(moment, "the singer has not stopped before it")
        lines[-2] = {**line(20, 80.0, "모두 다 (소리 질러 봐)"), "chars": [78.0, 78.2, 78.4, *[80.0 + 0.2 * i for i in range(7)]], "t": 78.0}
        moment = sing_along.fit({**CHOICE, "call": "자!", "times": 1}, lines, beats)
        self.assertAlmostEqual(moment["turns"][0]["t"], 80.2, places=1)
        self.assertIn("안 들려!", [c["text"] for c in moment["calls"]], "a shout in brackets is no word of the singer")

    def test_the_calls_are_told_from_the_lyrics_and_his_words_stand_out(self):
        moment = sing_along.fit(CHOICE, *song())
        cues = sing_along.cues(moment, {"STYLE": "bold poster"})
        self.assertEqual(list(cues), ["call0", "call1", "call2"])
        self.assertTrue(all('line="-1' in cue and "Nanum Pen Script" in cue for cue in cues.values()))
        cue = sing_along.asked('<cue layer="letters" font="x">모두 소리 질러</cue>', "모두 소리 질러", {"chars": [2, 5]})
        self.assertEqual(cue.count('color="2"'), 2)
        self.assertIn('<b size="0.42">모두</b>', cue)


class ReadTest(unittest.TestCase):
    def test_an_answer_is_read_and_what_is_no_answer_is_none(self):
        self.assertEqual({**sing_along.read(ANSWER), "why": ""}, CHOICE)
        self.assertEqual(sing_along.read("SING: no\nWHY: a lullaby"), {"sing": False, "why": "a lullaby"})
        for text in ("", "I would say yes", "SING: yes\nLINE: 3"):
            self.assertIsNone(sing_along.read(text), text)

    def test_calls_that_he_cannot_read_or_that_are_too_long_are_none(self):
        said = sing_along.read("SING: yes\nLINE: 3\nWORDS: x\nCALL: みんな\nEAR: 여러분 모두 다 같이 크게 노래해 주세요\nTIMES: 9")
        self.assertEqual((said["call"], said["ear"], said["times"]), ("", "", sing_along.TIMES))


class ChoiceTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        for patch in (mock.patch.object(songs, "HEARD", Path(folder.name)), mock.patch.object(model_choice, "pool", lambda role: [f"the one for {role}"])):
            patch.start()
            self.addCleanup(patch.stop)

    def choose(self, *answers, given=None):
        asked = []

        def stream(model, system, ask, tell, stop, *rest, **how):
            asked.append((model, ask))
            tell(answers[len(asked) - 1])

        with mock.patch.object(models, "stream_model", stream):
            return asyncio.run(sing_along.choose({"id": "a/b", "title": "노래"}, *(given or song()))), asked

    def test_the_model_for_songs_is_asked_once_and_its_choice_is_kept(self):
        chosen, asked = self.choose(ANSWER)
        self.assertEqual((chosen["line"], asked[0][0]), (20, "the one for song"))
        self.assertIn("20 ROOM", asked[0][1])
        self.assertEqual(self.choose()[0], chosen, "nobody is asked again")

    def test_a_place_without_room_is_refused_once_and_then_there_is_none(self):
        chosen, asked = self.choose(ANSWER.replace("LINE: 20", "LINE: 99"), ANSWER)
        self.assertEqual((chosen["line"], len(asked)), (20, 2))
        chosen, asked = self.choose(ANSWER.replace("LINE: 20", "LINE: 99"), "SING: no", given=song(late=((20, 81.0),)))
        self.assertEqual((chosen["sing"], len(asked)), (False, 2))

    def test_nobody_is_asked_about_a_song_that_has_no_room(self):
        self.assertEqual(self.choose(given=song(late=()))[0], None)


class PerformanceTest(StageTest):
    def test_the_page_gets_the_moment_with_the_song_and_the_gateway_is_told_when_it_is(self):
        async def play():
            lines, beats = song()
            p = performance.Performance.__new__(performance.Performance)
            sent, told = [], []

            async def send(msg, of=None):
                sent.append(msg)

            async def tell(msg):
                told.append(msg)

            sheet = {}
            p.track, p.song = {"id": "x", "title": "노래", "url": "http://x/y.m4a"}, {"title": "노래"}
            p.lines, p.beats, p.text, p.place = lines, beats, {l["n"]: l["text"] for l in lines}, {l["n"]: i for i, l in enumerate(lines)}
            p.at, p.since, p.moment = 0.0, None, 1
            known = asyncio.Event()
            known.set()
            p.concept = mock.Mock(known=known, sheet=sheet, sleeve={})
            p.look = mock.Mock(sheet=lambda: sheet)
            p.wishes = {"color": None, "size": 1, "translation": False, "looks": ""}
            p.session = mock.Mock(send=send, tell=tell, device="fold", away={})
            p.told, p.telling, p.scenes, p.sections, p.korean, p.along, p.invited = {}, asyncio.Lock(), [], [], {}, None, None
            with mock.patch.object(sing_along, "choose", mock.AsyncMock(return_value=CHOICE)), mock.patch.object(performance.type_direction, "ready", lambda cue: (cue, None)):
                await p._invite()
                await p._tell_all()
                again = performance.Performance.__new__(performance.Performance)
                again.__dict__ |= p.__dict__ | {"at": 60.0, "along": None, "told": {}}
                await again._invite()
            return sent, told, again.along

        sent, told, late = asyncio.run(play())
        music = next(m for m in sent if m.get("key") == "music")
        self.assertEqual([t["n"] for t in music["value"]["along"]["turns"]], [20, 21])
        self.assertEqual(sum('line="-10"' in m.get("xml", "") for m in sent), 1)
        self.assertEqual(len(told), 1, "once")
        self.assertEqual({k: told[0][k] for k in ("type", "device", "track_id", "words", "lines")}, {"type": "sing", "device": "fold", "track_id": "x", "words": WORDS, "lines": [WORDS]})
        json.dumps(told)
        self.assertIsNone(late, "too near: the camera is on its way there already")


if __name__ == "__main__":
    unittest.main()
