"""Check the Python wrapper and compare each port against the Python it replaces."""
import inspect
import os
import pickle
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "backend"))
CASES = sorted((ROOT / "backend/tests/native").glob("*.jsonl"))
JUDGE = [sys.executable, str(ROOT / "tools/native/same.py"), "--git", os.environ.get("VELODY_GIT", str(ROOT))]


class SameAsThePythonTest(unittest.TestCase):
    def test_every_ported_module_is_the_old_one(self):
        self.assertTrue(CASES, "no module is judged: backend/tests/native has no cases")
        with tempfile.TemporaryDirectory(prefix="velody-native-history-") as history:
            judge = [*JUDGE, "--history", history]
            prepared = subprocess.run([*judge, "--prepare"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=600)
            self.assertEqual(prepared.returncode, 0, prepared.stdout + prepared.stderr)
            for file in CASES:
                with self.subTest(module=file.stem):
                    done = subprocess.run([*judge, "--cases", str(file)], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=3)
                    self.assertEqual(done.returncode, 0, done.stdout + done.stderr)


class NativeMemoryTest(unittest.TestCase):
    def test_wrapper_remains_a_python_function(self):
        from memory import is_secret
        import velody_native

        self.assertTrue(inspect.isfunction(is_secret))
        self.assertEqual(str(inspect.signature(is_secret)), "(text: 'Any') -> 'bool'")
        self.assertIs(pickle.loads(pickle.dumps(is_secret)), is_secret)

        with mock.patch.object(velody_native, "memory") as part:
            part.is_secret.return_value = True
            self.assertIs(is_secret(text="plain"), True)
            part.is_secret.assert_called_once_with("plain")

    def test_only_workspace_sources_change_the_id(self):
        from velody_native import id_of

        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["logic"]\n')
            src = root / "logic/src"
            src.mkdir(parents=True)
            (root / "logic/Cargo.toml").write_text('[package]\nname = "logic"\n')
            before = id_of(root)
            (src / "lib.rs~").write_text("editor backup")
            (src / "loop").symlink_to(src, target_is_directory=True)
            (src / "alias.rs").symlink_to(src / "lib.rs~")
            (root / "target/src").mkdir(parents=True)
            (root / "target/src/lib.rs").write_text("build output")
            (root / "target/Cargo.toml").write_text("build output")
            self.assertEqual(id_of(root), before)
            plain = src / "lib.rs"
            plain.write_text("fn main() {}")
            self.assertNotEqual(id_of(root), before)
            plain.unlink()
            with (src / os.fsdecode(b"non-utf8-\xff.rs")).open("w") as source:
                source.write("// also a Rust source")
            self.assertNotEqual(id_of(root), before)


if __name__ == "__main__":
    unittest.main()
