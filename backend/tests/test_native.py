"""Check the Python wrapper and compare each port against the Python it replaces."""

import hashlib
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

    def test_what_a_source_embeds_changes_the_id(self):
        """A prompt or a table that is built in is part of the program: with the old ID the old module would go on running."""
        from velody_native import id_of

        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch) / "native"
            src = root / "logic/src"
            src.mkdir(parents=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["logic"]\n')
            (root / "logic/Cargo.toml").write_text('[package]\nname = "logic"\n')
            (src / "lib.rs").write_text('const NEAR: &str = include_str!("words.txt");\nconst FAR: &[u8] = include_bytes!(\n    "../../../skills.md"\n);\n')
            near, far = src / "words.txt", Path(scratch) / "skills.md"
            near.write_text("one")
            far.write_text("one")
            (src / "notes.txt").write_text("one")
            seen = [id_of(root)]
            (src / "notes.txt").write_text("two")  # nothing embeds it
            self.assertEqual(id_of(root), seen[0])
            for file in (near, far):
                file.write_text("two")
                seen.append(id_of(root))
            self.assertEqual(len(set(seen)), 3)

    def test_queue_build_id_follows_transitive_target_and_build_dependencies(self):
        from velody_native import id_of

        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            queue = root / "queue"
            manifests = {
                "queue": '[package]\nname = "queue"\n[target.\'cfg(unix)\'.dependencies]\nhelper = {path="../helper"}\n[dev-dependencies]\ntest = {path="../test"}',
                "helper": '[package]\nname = "helper"\n[build-dependencies]\nshared = {path="../shared"}',
                "shared": '[package]\nname = "shared"',
                "test": '[package]\nname = "test"',
            }
            for name, manifest in manifests.items():
                crate = root / name
                (crate / "src").mkdir(parents=True)
                (crate / "Cargo.toml").write_text(manifest)
            before = id_of(queue)
            (root / "test/src/lib.rs").write_text("// dev only")
            self.assertEqual(id_of(queue), before)
            (root / "shared/src/lib.rs").write_text("// build dependency")
            self.assertNotEqual(id_of(queue), before)

    def test_native_id_keeps_the_old_workspace_hash_through_an_ancestor_alias(self):
        from velody_native import id_of

        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch) / "target" / "checkout"
            native = root / "native"
            files = {
                "Cargo.toml": b'[workspace]\nmembers = ["logic"]',
                "Cargo.lock": b"lock",
                "rust-toolchain.toml": b"toolchain",
                "logic/Cargo.toml": b'[package]\nname = "logic"',
                "logic/src/lib.rs": b"pub fn f() {}",
            }
            for name, contents in files.items():
                at = native / name
                at.parent.mkdir(parents=True, exist_ok=True)
                at.write_bytes(contents)
            # The original loader hashes sorted workspace-relative paths and bytes, with NUL delimiters.
            old_id = hashlib.sha256(b"".join(os.fsencode(name) + b"\0" + files[name] + b"\0" for name in sorted(files, key=os.fsencode))).hexdigest()
            alias = Path(scratch) / "alias"
            alias.symlink_to(root, target_is_directory=True)
            self.assertEqual((id_of(native), id_of(alias / "native")), (old_id, old_id))


if __name__ == "__main__":
    unittest.main()
