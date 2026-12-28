"""A successful exit must not turn an incomplete comparison into a passing build."""

import importlib.util
import unittest
from pathlib import Path
from unittest.mock import patch


def runner(workspace):
    script = Path(__file__).resolve().parents[1] / workspace / "tests/judge/run.py"
    spec = importlib.util.spec_from_file_location(f"{workspace}_judge", script)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class JudgeResultsTest(unittest.TestCase):
    def test_queue_requires_every_selected_result_and_clean_shutdown(self):
        queue = runner("queue")
        names = {"an early job", "a late job"}
        early, late = "PASS an early job: done", "PASS a late job: done"
        clean = "0 failed, 2 passed; nothing left behind: no unit, no process, no folder"

        def problems(*lines):
            return queue._check_output("running", names, "\n".join(lines) + "\n")[1]

        self.assertEqual(problems(late, early, clean), [])
        for report in (
            (early, clean),
            (early, early, clean),
            (early, late, "PASS extra: done", clean),
            (early, "SKIP a late job: no manager", clean),
            (early, "TIMEOUT a late job: slow", clean),
            (early, late),
            (early, late, clean, clean),
            (early, late, "0 failed, 2 passed; LEFT BEHIND: a process"),
        ):
            with self.subTest(report=report):
                self.assertTrue(problems(*report))

    def test_an_empty_or_missing_contract_check_does_not_count(self):
        queue = runner("queue")
        lint = "check.py lint: 9 ok, 0 refused, 0 FAIL\n"
        examples = "check.py examples: 10 ok, 2 refused, 0 FAIL\n"
        tail = f"PASS {queue.CONTRACT_ROW}: checked\n0 failed, 1 passed; nothing left behind\n"
        for header in (lint + examples, lint, examples, lint * 2, lint + examples.replace("2 refused", "0 refused")):
            with self.subTest(header=header):
                _, problems = queue._check_output("interface", {queue.CONTRACT_ROW}, header + tail)
                self.assertEqual(bool(problems), header != lint + examples)

    def test_native_rejects_missing_duplicate_skipped_and_foreign_rows(self):
        native = runner("native")
        expected = {"R01", "R02"}
        summary = "--- 2 pass, 0 fail, 0 skip, 0 incomplete, 1.2s"
        good = f"PASS R01\nPASS R02: valid\n{summary}\n"
        native.check_output("bridge", expected, good)
        for bad in ("", good.split("\n", 1)[1], good.replace("R01", "R02"), good.replace("R02", "R03"), good.replace("PASS", "SKIP", 1), good.replace("0 incomplete", "1 incomplete")):
            with self.subTest(report=bad), self.assertRaises(ValueError):
                native.check_output("bridge", expected, bad)

    def test_a_dead_candidate_is_not_a_detected_regression(self):
        native = runner("native")
        for failure in ("FAIL R01: candidate did not start", "TIMEOUT R01: no reply", "FAIL R01: unexpected error"):
            text = f"{failure}\n--- 0 pass, 1 fail, 0 skip, 0 incomplete, 1.1s\n"
            with self.subTest(failure=failure), patch.object(native, "isolated", return_value=(0, text)), self.assertRaises(ValueError):
                native.control("bridge", {})
