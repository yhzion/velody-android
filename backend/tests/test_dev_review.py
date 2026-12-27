"""The reviewers of a change (``dev_review.py``): what counts as a fault, what as an end, and that they can publish nothing."""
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

# In place of omp: it writes into its file what its turn in the list says.
STAND_IN = """#!{python}
import json, os, re, sys, time
brief = open(sys.argv[-1].lstrip("@")).read()
out = re.search(r"Write (\\S+), at the very end", brief)[1]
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
        self.tree, self.out = self.tmp / "tree", self.tmp / "faults.json"
        self.tree.mkdir()
        self.words = self.tmp / "words"
        self.words.write_text("보관함 만들어 줘\n아이콘은 왼쪽에")

    def review(self, *does, patience=20.0, model="local/some-model"):
        with mock.patch.dict(os.environ, {"PATH": f"{self.tmp / 'bin'}:{os.environ['PATH']}", "DOES": json.dumps(does), "SEEN": str(self.tmp / "seen"), "GH_TOKEN": "secret"}), \
                mock.patch.object(model_choice, "current", lambda: {"review": model}), mock.patch("builtins.print"):
            dev_review.review(self.words, self.tree, "abc", self.out, patience)
        told = json.loads(self.out.read_text())
        self.assertEqual(told["head"], "abc")
        return told["reviews"]

    def seen(self, n=1):
        return json.loads((self.tmp / f"seen{n}").read_text())

    ONE = {"fault": "버튼이 아무것도 하지 않는다", "shown": "python3 probe.py: 0 presses", "where": "backend/actions.py:12"}
    TWO = {**ONE, "fault": "묻지 않고 지운다"}

    def test_what_they_have_found_is_handed_on_whole(self):
        self.assertEqual(self.review(json.dumps([self.ONE, self.TWO]), json.dumps([self.TWO])), [[self.ONE, self.TWO], [self.TWO]])

    def test_to_find_nothing_is_not_the_same_as_not_to_have_come_to_an_end(self):
        self.assertEqual(self.review("[]", None), [[], None])
        whole = json.dumps([self.ONE])
        for broken in ("", "no faults", "{}", "null", whole[:-9], json.dumps([{}]), json.dumps([{"fault": "  "}]), json.dumps(["a fault"]), json.dumps([{"fault": 3}])):
            self.assertEqual(self.review(broken, "[]"), [None, []], broken)

    def test_a_fault_counts_without_its_proof_and_a_broken_one_does_not_take_the_others_with_it(self):
        found = self.review(json.dumps([{"fault": "x", "shown": 7}, {"where": "a.py:1"}, 5, self.ONE]), "[]")[0]
        self.assertEqual(found, [{"fault": "x", "shown": "", "where": ""}, self.ONE])

    def test_one_that_does_not_come_to_an_end_is_stopped(self):
        began = time.monotonic()
        self.assertEqual(self.review("sleeps", "[]", patience=2.0), [None, []])
        self.assertLess(time.monotonic() - began, 10)

    def test_what_they_found_is_there_at_once_and_only_when_all_have_ended(self):
        written = []
        replace = os.replace
        with mock.patch.object(os, "replace", lambda a, b: (written.append(sorted(p.name for p in self.tmp.glob("seen*"))), replace(a, b))[1]):
            self.review("[]", "[]")
        self.assertEqual(written, [["seen1", "seen2"]])

    def test_only_a_model_on_this_computer_is_shown_the_journal(self):
        self.review("[]", "[]")
        self.assertIn("journalctl", self.seen()["brief"])
        self.review("[]", "[]", model="gpt-9")
        self.assertNotIn("journalctl", self.seen()["brief"])
        self.assertIn("Read no journal", self.seen()["brief"])

    def test_each_is_told_all_his_words_and_works_in_the_tree_with_the_chosen_model(self):
        self.review("[]", "[]")
        for n in (1, 2):
            seen = self.seen(n)
            self.assertIn("보관함 만들어 줘", seen["brief"])
            self.assertIn("아이콘은 왼쪽에", seen["brief"])
            self.assertEqual(Path(seen["cwd"]).resolve(), self.tree.resolve())
            self.assertIn("opencodex/local/some-model", seen["argv"])
        self.assertNotEqual(self.seen(1)["brief"], self.seen(2)["brief"], "none reads what another writes")

    def test_they_can_publish_nothing(self):
        self.review("[]", "[]")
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
