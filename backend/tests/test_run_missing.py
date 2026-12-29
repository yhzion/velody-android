"""backend/tests/run.py: a test left out for want of what is not on this machine is named in the summary, its module and what it
lacked; under CONTRACT_PLAY_NO_SKIP=1 the queue's two programs are no excuse (docs/job-queue.md 11)."""

import contextlib
import io
import os
import unittest
from unittest import mock

import run

MODULE = "test_contract_play"
ITS_ROW = f"LEFT OUT {MODULE}.ContractPlayTest.test_every_conversation [queue/gate]: {run.NOT_BUILT}\n"


class LeftOut(unittest.TestCase):
    def play(self, said: str, no_skip: str = "") -> tuple[int, str]:
        """`main` of one file whose only part said `said` and ended well: (its exit code, what it printed). CI itself says NO_SKIP=1."""
        done = mock.Mock(stdout=said, returncode=0)
        out = io.StringIO()
        with mock.patch.dict(os.environ, {"CONTRACT_PLAY_NO_SKIP": no_skip}), mock.patch.object(run, "MAY_BE_LEFT_OUT", run.may_be_left_out()):
            with mock.patch.object(run.subprocess, "run", return_value=done), mock.patch.object(run, "parts_of", return_value=1), contextlib.redirect_stdout(out):
                code = run.main([MODULE])
        return code, out.getvalue()

    def test_the_module_and_what_it_lacks_are_named(self):
        code, said = self.play(f"Ran 1 test in 0.0s\n\nOK (skipped=1)\n{ITS_ROW}")
        self.assertEqual(code, 0, said)
        self.assertRegex(said, rf"(?m)^left out {MODULE}: 1 test -- .*the queue is not built: backend/queue/target/debug/velody-queue")

    def test_no_skip_is_no_excuse(self):
        code, said = self.play(f"Ran 1 test in 0.0s\n\nOK (skipped=1)\n{ITS_ROW}", no_skip="1")
        self.assertEqual(code, 1, said)
        self.assertIn(f"FAILED in {MODULE}", said)

    def test_another_left_out_fails_the_file(self):
        code, said = self.play(f"Ran 1 test in 0.0s\n\nOK (skipped=1)\nLEFT OUT {MODULE}.ContractPlayTest.test_every_conversation: no browser was found\n")
        self.assertEqual(code, 1, said)
        self.assertIn(f"FAILED in {MODULE}", said)
