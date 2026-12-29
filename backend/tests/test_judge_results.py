"""A successful exit must not turn an incomplete comparison into a passing build."""

import importlib.util
import os
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch


BACKEND = Path(__file__).resolve().parents[1]


def _load(name, script):
    spec = importlib.util.spec_from_file_location(name, script)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def runner(workspace):
    return _load(f"{workspace}_judge", BACKEND / workspace / "tests/judge/run.py")


class JudgeScopeTest(unittest.TestCase):
    scope = _load("judge_scope", BACKEND / "tests/judge_scope.py")
    queue = BACKEND / "queue"
    judges = queue / "tests/judge"
    binaries = {"QUEUE_BIN": "'/external build/velody-queue'", "STORE_DRIVE": "'/external build/store-drive'"}

    def setUp(self):
        # Inspect the actual command and both environments without starting a scope or namespace.
        self.capture = self.enterContext(patch.object(self.scope, "_capture", return_value=(0, "")))

    def test_rejects_environment_overrides_before_launch(self):
        for key in (
            "HOME",
            "PATH",
            "LC_ALL",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "PYTHONHOME",
            "PYTHONPATH",
            "VELODY_JUDGE_PYTHON",
            "RUSTC",
            "RUSTC_WRAPPER",
            "RUSTUP_HOME",
            "CARGO_HOME",
            "CARGO_TARGET_DIR",
            "--split-string",
            "PATH=other",
            "QUEUE_BIN_EXTRA",
            "BRIDGE_BIN",
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.scope.isolated(Path(__file__), [], {**self.binaries, key: "/foreign"})
        for value in (None, "", "velody-queue", "/bin/sh", "/tmp/velody-queue --extra", "/tmp/\0/velody-queue"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                self.scope.isolated(Path(__file__), [], {**self.binaries, "QUEUE_BIN": value})
        for key in ("QUEUE_BIN", "PYTHONPATH", "GIT_CONFIG_GLOBAL", "OMP_NUM_THREADS"):
            with self.subTest(native=key), self.assertRaises(ValueError):
                self.scope.isolated(Path(__file__), [], {key: "/tmp/velody-queue"}, native=True)
        self.capture.assert_not_called()

    def test_only_canonical_queue_fixtures_get_privileged_modes(self):
        for script, options in (
            (self.judges / "store.py", {"manager": True}),
            (BACKEND / "tests/running.py", {"manager": True}),
            (BACKEND / "tests/restore.py", {"manager": True}),
            (self.judges / "running.py", {"manager": True, "native": True}),
            (self.judges / "restore.py", {"manager": True, "build": self.queue}),
            (self.judges / "store.py", {"build": self.queue}),
            (self.judges / "startup.py", {"build": BACKEND / "native"}),
        ):
            with self.subTest(script=script, options=options), self.assertRaises(ValueError):
                self.scope.isolated(script, [], {}, **options)
        self.capture.assert_not_called()

    def _check_launch(self, script, settings, *, manager=False, python="/usr/bin/python3", extra=None, **options):
        # Policy tests need neither the fixture files nor an installed venv.
        with patch.object(Path, "is_file", return_value=True):
            self.scope.isolated(script, [], settings, manager=manager, **options)
        call, outer, home = self.capture.call_args.args
        root = Path(home).parent
        runtime = f"/run/user/{os.getuid()}"
        self.assertEqual(outer, {"HOME": str(root / "home"), "PATH": str(root / "bin"), "LC_ALL": "C.UTF-8", "XDG_RUNTIME_DIR": runtime})
        self.assertEqual(home, outer["HOME"])
        inner = {**outer, **settings, **(extra or {}), "XDG_RUNTIME_DIR": runtime if manager else str(root / "run")}
        start = call.index("/usr/bin/env")
        self.assertEqual(call[start + 1], "-i")
        self.assertCountEqual(call[start + 2 : call.index("/usr/bin/unshare")], [f"{k}={v}" for k, v in inner.items()])
        self.assertIn("--net", call)
        self.assertIn("--no-new-privs", call)
        for flag in ("--pid", "--fork", "--mount-proc", "--kill-child"):
            self.assertEqual(flag in call, not manager)
        self.assertEqual(call[-4:], [python, "-I", "-B", str(script)])

    def test_queue_scope_contract_and_manager_exception(self):
        self.assertEqual(self.scope.CONTRACT_VERSION, 1)
        with patch.dict(os.environ, {"LD_PRELOAD": "/foreign", "VELODY_JUDGE_PYTHON": "/foreign/python"}):
            for name in ("running", "restore"):
                with self.subTest(name=name):
                    self._check_launch(self.judges / f"{name}.py", self.binaries, manager=True)
            cargo = {"CARGO_NET_OFFLINE": "true"}
            with patch.object(self.scope, "build_tools", return_value=cargo):
                self._check_launch(self.judges / "startup.py", self.binaries, build=self.queue, extra=cargo)

    def test_native_venv_and_control_inputs(self):
        root = str(BACKEND.parent)
        judges = BACKEND / "native/tests/judge"
        python = "/venv/bin/python"
        extra = {"OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1", "GIT_CONFIG_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0"}
        with patch.dict(os.environ, {"VELODY_JUDGE_PYTHON": python, "PYTHONPATH": "/foreign"}):
            for script, settings in (
                ("bridge/accept.py", {"BRIDGE_BIN": "/build/velody-bridge", "BRIDGE_REPO": root, "BRIDGE_TREE": root, "ROWS": "R01,R02"}),
                ("stage/accept.py", {"STAGE_BIN": "/build/velody-stage", "STAGE_REPO": root}),
                ("network/accept.py", {"OUT_DOOR": "/build/velody-net-door", "VELODY_ROOT": root, "OUT_JOBS": "3"}),
                ("programs/judge_cheats.py", {"VELODY_ROOT": root, "OUT_JOBS": "3"}),
            ):
                with self.subTest(script=script):
                    self._check_launch(judges / script, settings, native=True, python=python, extra=extra)
            self._check_launch(judges / "parity.py", {})


class JudgeCaptureTest(unittest.TestCase):
    def capture(self, body, limit=5):
        scope = _load("judge_scope", BACKEND / "tests/judge_scope.py")
        scope.LIMIT_S = limit
        call = ["/usr/bin/timeout", "--kill-after=0.2", str(limit), sys.executable, "-IB", "-c", body]
        return scope._capture(call, {}, "/")

    def test_only_an_expired_limit_is_a_timeout(self):
        self.assertEqual(self.capture("print('fine')"), (0, "fine\n"))
        self.assertEqual(self.capture("raise SystemExit(3)"), (3, ""))
        self.assertEqual(self.capture("raise SystemExit(137)"), (137, ""))
        for body in ("import time; time.sleep(60)", "import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(60)"):
            with self.subTest(body=body), self.assertRaises(subprocess.TimeoutExpired):
                self.capture(body, 0.3)

    def test_a_flood_or_a_word_on_stderr_is_refused(self):
        for body in ("print('x' * 300000)", "import sys; print('fine'); print('oops', file=sys.stderr)"):
            with self.subTest(body=body), self.assertRaises(ChildProcessError):
                self.capture(body)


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
