import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class RetiredTest(unittest.TestCase):
    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.root, env=self.env, capture_output=True, text=True, timeout=10, check=True).stdout.strip()

    def save(self):
        self.git("add", "backend")
        self.git("-c", "user.name=A", "-c", "user.email=a@b", "commit", "-qm", "fixture")
        return self.git("rev-parse", "HEAD")

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.env = {"HOME": str(self.root), "PATH": os.environ["PATH"], "GIT_CONFIG_SYSTEM": os.devnull}
        self.script = self.root / "tools/native/drift.py"
        self.script.parent.mkdir(parents=True)
        shutil.copyfile(Path(__file__).resolve().parents[2] / "tools/native/drift.py", self.script)
        self.git("init", "-q", "-b", "main")
        self.native = self.root / "backend/native"
        self.native.mkdir(parents=True)
        (self.native / "served.toml").touch()
        self.worker = self.root / "backend/job.py"
        self.worker.write_text("LIMIT = 4\ndef run(): return LIMIT\n")
        self.base = base = self.save()
        self.git("switch", "-qc", "port")
        (self.native / "ported.toml").write_text(f'[job]\nfrom = "{base}"\nretired = "{base}"\nfunctions = []\noutside = ["run"]\n')

    def check(self, code, message):
        result = subprocess.run([sys.executable, self.script, "main"], cwd=self.root, env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, code, result.stderr + result.stdout)
        self.assertIn(message, result.stdout)

    def test_a_verified_deletion_does_not_hide_a_main_change(self):
        self.worker.unlink()
        self.save()
        self.check(0, "0 changes")
        self.git("switch", "-q", "main")
        self.worker.write_text("LIMIT = 3\ndef run(): return LIMIT\n")
        self.save()
        self.git("switch", "-q", "port")
        self.check(1, "backend/job.py: run, main: LIMIT")

    def test_retirement_does_not_waive_edits_before_deletion_or_a_restored_worker(self):
        self.worker.write_text("LIMIT = 5\ndef run(): return LIMIT\n")
        self.save()
        self.worker.unlink()
        self.save()
        self.check(1, "changed before removal")
        self.worker.touch()
        self.save()
        self.check(1, "retired file is still in HEAD")

    def retire_run(self, anchor, name="run"):
        (self.native / "ported.toml").write_text(f'[job]\nfrom = "{self.base}"\nfunctions = []\noutside = ["run"]\nretired_functions = {{ {name} = "{anchor}" }}\n')
        self.worker.write_text("LIMIT = 4\n")
        self.save()

    def test_partial_retirement_observes_upstream_and_later_restorations(self):
        self.retire_run(self.base)
        self.worker.write_text("LIMIT = 4\nother = 2\n")
        self.save()
        self.check(0, "0 changes")
        self.git("switch", "-q", "main")
        self.worker.write_text("LIMIT = 3\ndef run(): return LIMIT\n")
        self.save()
        self.git("switch", "-q", "port")
        self.check(1, "backend/job.py: run, main: LIMIT")
        self.worker.write_text("LIMIT = 4\ndef run(): return LIMIT\n")
        self.save()
        self.check(1, "retired function is still present")
        self.retire_run(self.base)
        self.check(1, "removal parent differs")

    def test_partial_retirement_cannot_hide_a_changed_dependency(self):
        self.worker.write_text("LIMIT = 5\ndef run(): return LIMIT\n")
        last = self.save()
        self.retire_run(last)
        self.check(1, "run: changed before removal")

    def test_partial_retirement_must_name_the_actual_removal_parent(self):
        self.worker.write_text("LIMIT = 5\ndef run(): return LIMIT\n")
        self.save()
        self.retire_run(self.base)
        self.check(1, "removal parent differs")

    def test_partial_retirement_cannot_hide_a_missing_file_or_an_unknown_name(self):
        self.retire_run(self.base, "wrong")
        self.check(1, "wrong: no such ported function")
        self.worker.unlink()
        self.save()
        self.check(1, "partial retirement requires a live module")

    def test_remaining_functions_are_still_checked(self):
        self.worker.write_text("LIMIT = 4\ndef run(): return LIMIT\ndef live(): return 1\n")
        before = self.save()
        (self.native / "ported.toml").write_text(f'[job]\nfrom = "{before}"\nfunctions = ["live"]\noutside = ["run"]\nretired_functions = {{ run = "{before}" }}\n')
        self.worker.write_text("LIMIT = 4\ndef live(): return 2\n")
        self.save()
        self.check(1, "live, here: live")

    def test_a_removal_is_still_found_after_the_branch_was_merged(self):
        """Seen from main, the merge itself drops the file or function, and its first parent never knew the port."""
        self.retire_run(self.base)
        added = self.root / "backend/late.py"
        added.write_text("def late(): return 1\n")
        late = self.save()
        added.unlink()
        with (self.native / "ported.toml").open("a") as ported:
            ported.write(f'\n[late]\nfrom = "{late}"\nretired = "{late}"\nfunctions = []\noutside = ["late"]\n')
        self.save()
        self.git("switch", "-q", "main")
        self.git("-c", "user.name=A", "-c", "user.email=a@b", "merge", "-q", "--no-ff", "-m", "merge", "port")
        self.check(0, "0 changes")
