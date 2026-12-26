"""From two archives on the disk to a candidate and its review, with every stage as it is: only the dancers and the cameras are made up."""
import hashlib
import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest import mock

import numpy as np
import test_stage_editions as ledger
import test_stage_formation as filmed
import test_stage_scorebook as score
from test_stage_dance_review import rehearsal
from test_stage_sandbox import StageTest

import editions
import premium_build
import song_library
import stage_shots

SONG, STAGE = ledger.SONG, ledger.STAGE
N, CUT = filmed.N, score.CUT
LATE = 1.5  # seconds of both videos before the recording begins, as the manifest says
AROUND = 2  # pictures that they show before and after it


def supply(folder):
    """Writes request.json, hall.npz and tv.npz into the folder, as an operator hands them over: the trio of test_stage_scorebook.footage(), filmed by its
    two cameras. Returns where everybody really is, {member: (n, 2)}. The framings are only an example of what an operator marks."""
    cast = {"a": filmed.dancer([(0, -1.3, .2), (40, -1.3, .2), (72, -1.7, -.2)], 1), "b": filmed.dancer([(0, 1.3, 0)], 2, jump=(50, 66)),
            "c": filmed.dancer([(0, 0, .3), (70, 0, .3), (110, 0, -.3)], 3)}
    first = {"a": 0, "b": 0, "c": 30}
    at = np.arange(-AROUND, N + AROUND)
    t, at = at / 30 + LATE, np.clip(at, 0, N - 1)
    hall = [(i, cast[who][1], first[who], N) for i, who in enumerate(cast, 1)]
    tv = [(i + 10 * k, cast[who][1], max(lo, first[who]), hi) for k, (lo, hi) in enumerate(((0, CUT), (CUT, N)), 1) for i, who in enumerate(cast, 1)]
    directed = score.PAN + [score.SIDE] * (N - CUT)
    np.savez(folder / "hall.npz", **filmed.film([score.HALL] * len(at), hall, t=t, at=at))
    np.savez(folder / "tv.npz", **filmed.film([directed[i] for i in at], tv, shot=(at >= CUT).astype(int), t=t, at=at))
    marks = {"hall": filmed.calibration(score.HALL),
             "tv": [{"t": LATE, **filmed.calibration(score.PAN[0])}, {"t": LATE + (N - 1) / 30, **filmed.calibration(score.SIDE)}]}
    told = rehearsal(N)
    for section in told["sections"]:  # what these three do: b keeps upright, also in the air
        section["gestures"] = [{"kind": "hold", "from": section["from"], "till": section["till"], "member": "b", "bone": "chest"}] if section["key"] else []
    request = {
        "manifest": score.manifest(),
        "sources": [{"id": name, "archive": f"{name}.npz", "tracks": {str(track): "abc"[track % 10 - 1] for track, *_ in people}, "calibration": marks[name]}
                    for name, people in (("hall", hall), ("tv", tv))],
        "sections": told["sections"],
        "views": {view: {who: {"framing": one["framing"].tolist()} for who, one in shown.items()} for view, shown in told["camera"]["views"].items()}}
    (folder / "request.json").write_text(json.dumps(request))
    return {who: root for who, (root, _) in cast.items()}


class PipelineTest(StageTest):
    def setUp(self):
        super().setUp()
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.folder = root / "private"
        self.folder.mkdir()
        for module in (editions, song_library):  # one file for both, as on the workstation
            self.enterContext(mock.patch.object(module, "DATABASE", root / "ledger/stage-library.sqlite3"))
        self.roots = supply(self.folder)
        self.report = premium_build.prepare(self.folder, premium_build.read(self.folder, "request.json"), {})
        self.assertEqual((self.report["state"], [(b["stage"], b["rule"]) for b in self.report["blockers"]]), ("candidate", [("review", "not_reviewed")]), self.report["blockers"])
        self.package, self.reference = (json.loads(self.kept(kind).read_text()) for kind in ("package", "reference"))
        self.made = editions._unpacked(self.package, score.manifest())

    def kept(self, kind):
        return next((self.folder / "prepared").glob(f"*/{kind}-{self.report[kind]}.json"))

    def on_stage(self):
        return editions.playable({"id": SONG, "edition": STAGE, "duration_ms": N * 1000 // 30})

    def drawn(self):
        """What a page would measure that draws the package exactly and hides nothing."""
        got = deepcopy(self.reference) | {"package": self.report["package"], "renderer": editions.renderer()}
        for who, actor in got["actors"].items():
            actor.update({k: self.made["cast"][who][k] for k in ("bones", "root")})
        got["camera"] |= {"rail": self.made["rail"], "aim": self.made["aim"], "views": rehearsal(N)["camera"]["views"],
                          "focus": {who: np.array(actor["track"]) > 0 for who, actor in self.reference["actors"].items()}}
        return got

    def judge(self, got):
        (self.folder / "rendered.json").write_text(json.dumps(got, default=lambda v: v.tolist()))
        return premium_build.review(self.folder, "rendered.json")

    def test_two_archives_become_a_package_and_a_measurement_of_its_own(self):
        self.assertEqual({s["id"]: (s["used"], s["archive"]) for s in self.report["sources"]},
                         {name: (True, hashlib.sha256((self.folder / f"{name}.npz").read_bytes()).hexdigest()) for name in ("hall", "tv")})
        self.assertEqual(editions.digest(self.package), self.report["package"])
        self.assertEqual({p["id"]: p["on"] for p in self.package["members"]}, {"a": [[0, N]], "b": [[0, N]], "c": [[30, N]]})
        for who, actor in self.reference["actors"].items():
            with self.subTest(who):
                seen, root, mine = np.array(actor["observed"]), np.array(actor["root"]), self.made["cast"][who]
                self.assertGreater(seen.sum(), .9 * mine["on"].sum())
                self.assertLess(np.linalg.norm(root - self.roots[who], axis=1)[seen].max(), .2)
                # the evidence is not read back from the package: that one is rounded, and this is not
                rounded, turned = np.abs(root - mine["root"]).max(), editions._angles(np.array(actor["bones"]), mine["bones"])[seen].max()
                self.assertTrue(0 < rounded < 1e-4, rounded)
                self.assertTrue(0 < turned < editions.NEAR["bones"], turned)

        self.assertEqual(self.package["camera"]["shot"], [0] * CUT + [1] * (N - CUT))
        self.assertEqual([(s["from"], s["source"], s["basis"], s["video_from"], s["active"]) for s in self.report["shots"] if s["kind"] == "cut"],
                         [(CUT, "tv", "camera", round(CUT / 30 + LATE, 3), True)])
        self.assertEqual(stage_shots.camera(SONG, STAGE), [s for s in self.report["shots"] if s["active"]])
        self.assertIsNone(self.on_stage())

    def test_only_a_whole_rehearsal_of_this_very_package_is_judged_and_nothing_is_approved(self):
        with self.assertRaises(FileNotFoundError):
            premium_build.review(self.folder, "rendered.json")
        with self.assertRaisesRegex(ValueError, "another package"):
            self.judge(self.drawn() | {"package": "0" * 64})
        file = self.kept("package")
        before = file.read_text()
        file.write_text(json.dumps(self.package | {"roles": []}))
        with self.assertRaisesRegex(ValueError, "changed after"):
            self.judge(self.drawn())
        file.write_text(before)
        self.assertEqual([b["rule"] for b in editions.missing(SONG, STAGE)], ["not_reviewed"])  # none of these was a review

        plain = self.judge(self.drawn())
        self.assertEqual([i for i in plain["issues"] if i["axis"] == "evidence" or i["rule"].startswith("package_")], [])
        self.assertIsNone(self.on_stage())

        def moved(got):
            got["actors"]["a"]["root"] = got["actors"]["a"]["root"] + [.5, 0]

        def turned(got):
            got["actors"]["a"]["bones"] = -got["actors"]["a"]["bones"]

        def copied(got):
            for who, actor in got["actors"].items():
                actor.update({k: self.reference["actors"][who][k] for k in ("bones", "root")})

        cases = {
            "package_path": moved, "package_dance": turned, "compared_with_itself": copied,
            "package_cuts": lambda got: got["camera"].update(shot=[0] * N),
            "other_renderer": lambda got: got.update(renderer="another"),
            "cast": lambda got: got["actors"].pop("b"),
            "missing_or_invalid_measurement": lambda got: got["actors"]["b"].update(bones=None),  # in none of the pictures
            "viewport": lambda got: got["camera"]["views"].pop("475x751"),
        }
        for rule, change in cases.items():
            with self.subTest(rule):
                got = self.drawn()
                change(got)
                result = self.judge(got)
                self.assertIn(result["verdict"], ("redo", "incomplete"))
                self.assertIn(rule, {i["rule"] for i in result["issues"]} - {i["rule"] for i in plain["issues"]})
        self.assertIsNone(self.on_stage())
        self.assertLessEqual({b["stage"] for b in editions.missing(SONG, STAGE)}, premium_build.WAITING)
        self.assertNotEqual(editions.missing(SONG, STAGE), [])


if __name__ == "__main__":
    unittest.main()
