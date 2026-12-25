"""The way of a made-up trio from supplied files to the operator's word. Nothing here is filmed, sung or danced by anybody."""
import contextlib
import importlib.util
import io
import json
import sqlite3
import stat
import tempfile
from copy import deepcopy
from pathlib import Path
from unittest import main, mock

import numpy as np
import test_stage_editions as ledger
import test_stage_formation as floor
from test_stage_sandbox import StageTest

import editions
import formation
import premium_build

_spec = importlib.util.spec_from_file_location("premium_cli", Path(__file__).resolve().parents[2] / "tools/dance/premium.py")
cli = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cli)

SONG, STAGE = ledger.SONG, ledger.STAGE
FOUND = {"actors": {}, "camera": None, "sources": [], "conflicts": [], "gaps": [], "blockers": []}


class PremiumTest(StageTest):
    def setUp(self):
        super().setUp()
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.folder = self.root / "private"
        self.folder.mkdir()
        (self.root / "take.js").write_text("")
        self.enterContext(mock.patch.multiple(editions, DATABASE=self.root / "ledger/stage-library.sqlite3", WEB=self.root))
        self.m = ledger.manifest()
        self.reference, self.rendered, self.package = ledger.LedgerTest.rehearse(self)
        self.book = self.enterContext(mock.patch.object(premium_build, "scorebook"))
        self.book.compose.return_value, self.book.reference.return_value = self.package, self.reference
        self.enterContext(mock.patch.object(premium_build, "stage_shots")).record.return_value = []
        for n, name in enumerate(("tv", "hall")):
            self.archive(name, t=np.array([float(n)]))
        self.request = {"manifest": self.m, "sources": [{"id": name, "archive": f"{name}.npz", "tracks": {"1": "a", "2": "b", "3": "c"}} for name in ("tv", "hall")],
                        "sections": [{"name": "all"}], "views": {"wide": {}}}

    def archive(self, name, **data):
        np.savez(self.folder / f"{name}.npz", **({k: np.zeros(1) for k in formation.SHAPES} | {"track": np.array([1, 2, 3])} | data))

    def prepare(self, archives=None, **found):
        with mock.patch.object(formation, "recover", return_value=FOUND | found) as self.recover:
            return premium_build.prepare(self.folder, self.request, archives or {})

    def rehearsed(self, **other):
        (self.folder / "rendered.json").write_text(json.dumps(self.rendered | other, default=lambda v: v.tolist()))
        return premium_build.review(self.folder, "rendered.json")

    def told(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            status = cli.main([str(a) for a in argv])
        self.assertEqual(err.getvalue(), "")
        return status, json.loads(out.getvalue())

    def rules(self, report, stage):
        return {b["rule"] for b in report["blockers"] if b["stage"] == stage}

    def test_a_candidate_waits_for_a_review_and_then_for_the_operator(self):
        report = self.prepare()
        self.assertEqual((report["state"], self.rules(report, "review")), ("candidate", {"not_reviewed"}), report["blockers"])
        for path in (self.folder / "prepared").rglob("*"):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o700 if path.is_dir() else 0o600, path)
        result = self.rehearsed()
        self.assertEqual(result["verdict"], "pass", result["issues"])
        self.assertEqual(self.prepare()["state"], "candidate")  # a pass is no approval
        for wrong in (result["package"], result["digest"][:16], result["digest"].upper()):
            self.assertEqual(self.told("approve", SONG, STAGE, wrong)[0], 2)
        self.assertIsNone(editions.playable(ledger.TRACK))
        self.assertEqual(self.told("approve", SONG, STAGE, result["digest"])[0], 0)
        self.assertEqual(editions.playable(ledger.TRACK), self.package)
        self.assertEqual(self.prepare()["state"], "approved")
        self.package["camera"]["aim"][0] = [0, .501, 0]
        report = self.prepare()
        self.assertEqual((report["state"], self.rules(report, "review")), ("candidate", {"not_reviewed"}))  # the approval was for the other one

    def test_only_the_present_candidate_is_reviewed(self):
        with self.assertRaises(ValueError):
            self.rehearsed()
        self.prepare()
        with self.assertRaises(ValueError):
            self.rehearsed(package="another")
        home = next((self.folder / "prepared").iterdir())
        kept = next(home.glob("reference-*.json"))
        before = kept.read_text()
        kept.write_text(before.replace("0.8", "0.7", 1))
        with self.assertRaises(ValueError):
            self.rehearsed()
        kept.write_text(before)
        editions.save(self.m | {"facts": []})
        with self.assertRaises(ValueError):
            self.rehearsed()
        report = self.prepare(blockers=[{"scope": "member", "id": "a", "from": 3, "till": 40, "why": "hidden"}])
        self.assertEqual((report["state"], self.rules(report, "recovery")), ("incomplete", {"hidden"}))
        self.assertTrue(kept.exists())
        with self.assertRaises(ValueError):  # though a package lies there
            self.rehearsed()
        self.prepare()
        self.assertEqual(self.rehearsed()["verdict"], "pass")

    def test_no_file_outside_of_the_folder_is_opened(self):
        outside = self.root / "outside.npz"
        (self.folder / "hall.npz").rename(outside)
        (self.folder / "link.npz").symlink_to(outside)
        for name in ("../outside.npz", str(outside), "link.npz", "https://example.invalid/hall.npz"):
            for key in ("archive", "video"):
                with self.subTest(name, key=key):
                    self.request["sources"][1] = {"id": "hall", key: name}
                    self.assertEqual(self.prepare()["state"], "refused")
        self.request["sources"][1] = {"id": "hall"}
        self.assertEqual(self.prepare({"hall": outside})["state"], "refused")
        self.recover.assert_not_called()
        self.assertIsNone(editions.load(SONG, STAGE))
        with self.assertRaises(ValueError):
            premium_build.review(self.folder, "../rendered.json")

    def test_a_source_that_proves_nothing_is_named_and_left_out(self):
        def manifest(**new):
            return lambda: self.m["sources"][1].update(new)

        def seen():
            self.m["roster"]["members"][1]["seen"][1]["certainty"] = "uncertain"

        cases = [
            ("not_analysed", manifest(status="discovered")), ("other_performance", manifest(performance="second")), ("not_laid_over", manifest(offset=None)),
            ("missing_archive", lambda: self.request["sources"][1].update(archive="none.npz")),
            ("unreadable_archive", lambda: self.archive("hall", t=np.array([{"a": 1}], object))),  # a pickle is never opened
            ("unreadable_archive", lambda: (self.folder / "hall.npz").write_bytes(b"PK\3\4 broken")),
            ("same_archive", lambda: (self.folder / "hall.npz").write_bytes((self.folder / "tv.npz").read_bytes())),
            ("unconfirmed_identity", seen), ("unknown_track", lambda: self.archive("hall", track=np.array([1, 3]))),
        ]
        first, files = deepcopy(self.request), {name: (self.folder / f"{name}.npz").read_bytes() for name in ("tv", "hall")}
        for n, (rule, change) in enumerate(cases):
            with self.subTest(rule, n=n):
                self.request = deepcopy(first)
                self.m = self.request["manifest"]
                for name, raw in files.items():
                    (self.folder / f"{name}.npz").write_bytes(raw)
                change()
                report = self.prepare()
                self.assertEqual((report["state"], self.rules(report, "source")), ("incomplete", {rule}))
                given = {s["id"]: s["tracks"] for s in self.recover.call_args.args[0]}
                self.assertEqual(given["tv"], {"1": "a", "2": "b", "3": "c"})
                self.assertEqual(given.get("hall"), {"1": "a", "3": "c"} if rule in ("unconfirmed_identity", "unknown_track") else None)

    def test_the_operator_reads_every_gap_in_order(self):
        self.m["roles"].pop(0)
        self.request["sources"][1] |= {"archive": None, "tracks": {}}
        for key in ("sections", "views"):
            del self.request[key]
        self.book.compose.side_effect = ValueError("nobody is seen whole")
        (self.folder / "request.json").write_text(json.dumps(self.request))
        with mock.patch.object(formation, "recover", return_value=FOUND):
            status, report = self.told("prepare", self.folder)
            self.assertEqual(self.told("prepare", self.folder, "--archive", "hall=../hall.npz")[0], 2)
        self.assertEqual((status, report["state"]), (1, "incomplete"))
        stages = [b["stage"] for b in report["blockers"]]
        self.assertEqual(stages, sorted(stages, key=premium_build.STAGES.index))
        self.assertLessEqual({"no_speaker", "missing_archive", "not_composed", "no_sections", "no_views"}, {b["rule"] for b in report["blockers"]})
        self.assertIsNone(report["package"])

    def test_a_measurement_that_is_no_number_is_no_reference(self):
        self.reference["actors"]["a"]["root"][5] = np.nan
        report = self.prepare()
        self.assertEqual((report["state"], report["reference"], self.rules(report, "reference")), ("incomplete", None, {"not_measured"}))

    def test_storage_that_fails_is_no_finding_about_the_camera(self):
        record = premium_build.stage_shots.record
        for broken in (OSError("no space left"), sqlite3.OperationalError("database is locked")):
            with self.subTest(repr(broken)):
                record.side_effect = broken
                with self.assertRaises(type(broken)):
                    self.prepare()
                self.assertEqual(list((self.folder / "prepared").rglob("report.json")), [])
        record.side_effect = ValueError("not the clock of the manifest")
        report = self.prepare()
        self.assertEqual((report["state"], self.rules(report, "camera")), ("incomplete", {"not_recorded"}))
        record.side_effect = None
        self.assertEqual(self.prepare()["state"], "candidate")

    def test_a_blocker_names_its_source_as_the_manifest_does(self):
        report = self.prepare(blockers=[{"scope": scope, "id": name, "from": 3, "till": 40, "why": "hidden"} for scope, name in (("source", "hall "), ("camera", None))])
        self.assertEqual([b["what"] for b in report["blockers"] if b["stage"] == "recovery"], ["source hall ", "camera"])

    def test_the_clock_and_the_names_are_those_of_the_manifest(self):
        root, points = floor.dancer([(0, -1, .2)], 1)
        other = floor.dancer([(0, 1, -.2)], 1)[1]
        hall = floor.wide([(1, points, 0, floor.N), (2, other, 0, floor.N)], {})
        self.archive("hall", **{**hall["data"], "t": hall["data"]["t"] + 1.5})  # the recording begins there, says the manifest
        self.m["recording"] |= {"duration_ms": 4000, "frames": floor.N}
        self.m["roster"]["members"][1]["seen"][1]["certainty"] = "uncertain"
        self.request["sources"] = [{"id": "hall", "archive": "hall.npz", "tracks": {"1": "a", "2": "b"}, "calibration": hall["calibration"]}]
        premium_build.prepare(self.folder, self.request, {})
        actors = self.book.compose.call_args.args[1]["actors"]
        seen = actors["a"]["observed"]
        self.assertGreater(seen.mean(), .9)
        self.assertLess(np.abs(actors["a"]["root"][seen] - root[seen]).max(), .1)
        self.assertFalse(actors["b"]["observed"].any())


if __name__ == "__main__":
    main()
