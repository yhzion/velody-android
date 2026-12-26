"""The reviewers of a change (``dev_review.py``): what counts as a verdict, and that they can publish nothing."""
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import dev_review
import model_choice

# In place of omp: it does to the verdict file what its turn in the list says.
STAND_IN = """#!{python}
import json, os, re, sys, time
brief = open(sys.argv[-1].lstrip("@")).read()
out = re.search(r"Write your verdict to (\\S+):", brief)[1]
n = int(re.search(r"reviewer-(\\d)", out)[1])
json.dump({{"argv": sys.argv, "cwd": os.getcwd(), "brief": brief, "env": dict(os.environ)}}, open(os.environ["SEEN"] + str(n), "w"))
does = json.loads(os.environ["DOES"])[n - 1]
if does == "sleeps":
    time.sleep(30)
elif does is not None:
    time.sleep(0.2 * n)
    open(out, "w").write(does)
"""


class ReviewTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(__import__("shutil").rmtree, self.tmp, True)
        (self.tmp / "bin").mkdir()
        omp = self.tmp / "bin/omp"
        omp.write_text(STAND_IN.format(python=sys.executable))
        omp.chmod(0o755)
        self.tree, self.out = self.tmp / "tree", self.tmp / "verdicts.json"
        self.tree.mkdir()
        self.words = self.tmp / "words"
        self.words.write_text("보관함 만들어 줘\n아이콘은 왼쪽에")

    def review(self, *does, patience=20.0):
        with mock.patch.dict(os.environ, {"PATH": f"{self.tmp / 'bin'}:{os.environ['PATH']}", "DOES": json.dumps(does), "SEEN": str(self.tmp / "seen"), "GH_TOKEN": "secret"}), \
                mock.patch.object(model_choice, "current", lambda: {"review": "local/some-model"}), mock.patch("builtins.print"):
            dev_review.review(self.words, self.tree, "abc", self.out, patience)
        told = json.loads(self.out.read_text())
        self.assertEqual(told["head"], "abc")
        return [verdict["ok"] for verdict in told["verdicts"]], told

    def seen(self, n=1):
        return json.loads((self.tmp / f"seen{n}").read_text())

    def test_only_the_first_line_is_a_verdict(self):
        self.assertEqual(self.review("DOES IT\nall well", "DOES NOT DO IT\n1. the button does nothing", "DOES IT")[0], [True, False, True])
        self.assertEqual(self.review("", "I think it DOES IT", "The question was:\nDOES IT")[0], [None, None, None])
        self.assertEqual(self.review(None, "DOES IT, mostly", "**DOES NOT DO IT**\n")[0], [None, None, False])

    def test_what_a_reviewer_found_is_handed_on(self):
        told = self.review("DOES NOT DO IT\nthe button does nothing", "DOES IT", "DOES IT")[1]
        self.assertIn("the button does nothing", told["verdicts"][0]["text"])

    def test_one_that_does_not_come_to_an_end_is_no_pass_and_is_stopped(self):
        began = time.monotonic()
        self.assertEqual(self.review("sleeps", "DOES IT", "DOES IT", patience=2.0)[0], [None, True, True])
        self.assertLess(time.monotonic() - began, 10)

    def test_the_verdicts_are_there_at_once_and_only_when_all_have_ended(self):
        written = []
        replace = os.replace
        with mock.patch.object(os, "replace", lambda a, b: (written.append(sorted(p.name for p in self.tmp.glob("seen*"))), replace(a, b))[1]):
            self.review("DOES IT", "DOES IT", "DOES IT")
        self.assertEqual(written, [["seen1", "seen2", "seen3"]])

    def test_each_is_told_all_his_words_and_works_in_the_tree_with_the_chosen_model(self):
        self.review("DOES IT", "DOES IT", "DOES IT")
        for n in (1, 2, 3):
            seen = self.seen(n)
            self.assertIn("보관함 만들어 줘", seen["brief"])
            self.assertIn("아이콘은 왼쪽에", seen["brief"])
            self.assertEqual(Path(seen["cwd"]).resolve(), self.tree.resolve())
            self.assertIn("opencodex/local/some-model", seen["argv"])
        self.assertNotEqual(self.seen(1)["brief"], self.seen(2)["brief"], "none reads the verdict of another")

    def test_they_can_publish_nothing(self):
        self.review("DOES IT", "DOES IT", "DOES IT")
        env = self.seen()["env"]
        self.assertNotIn("secret", env.values())
        subprocess.run(["git", "init", "-q", str(self.tree)], check=True)
        for remote in ("https://github.com/yhzion/velody-android.git", "git@github.com:yhzion/velody-android.git", "ssh://git@github.com/yhzion/velody-android.git"):
            pushed = subprocess.run(["git", "-c", "user.name=a", "-c", "user.email=a@b", "push", "--dry-run", remote, "HEAD"], cwd=self.tree, env=env, capture_output=True, text=True, timeout=20)
            self.assertNotEqual(pushed.returncode, 0)
            where = subprocess.run(["git", "ls-remote", "--get-url", remote], cwd=self.tree, env=env, capture_output=True, text=True).stdout
            self.assertIn("github.com", where, "reading is another matter")
            subprocess.run(["git", "remote", "remove", "x"], cwd=self.tree, capture_output=True)
            subprocess.run(["git", "remote", "add", "x", remote], cwd=self.tree, check=True)
            to = subprocess.run(["git", "remote", "get-url", "--push", "x"], cwd=self.tree, env=env, capture_output=True, text=True).stdout
            self.assertTrue(to.startswith("file:///nonexistent/"), to)


if __name__ == "__main__":
    unittest.main()
