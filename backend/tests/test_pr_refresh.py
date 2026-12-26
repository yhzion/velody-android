import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import pr_refresh

LOG = "# Changelog\n\n## [Unreleased]\n\n## [1.2.3] - 2026-12-01\n\n### Changed\n\n- 처음\n"


def git(where, *args):
    return subprocess.run(["git", "-C", str(where), *args], check=True, capture_output=True, text=True).stdout


def files(where, version, code, entry="", other=None):
    (where / "gradle.properties").write_text(f"a=1\nVELODY_VERSION_NAME={version}\nVELODY_VERSION_CODE={code}\n")
    (where / "backend").mkdir(exist_ok=True)
    (where / "backend/protocol.py").write_text(f'X = 1\nSERVER_VERSION = "{version}"\n')
    (where / "CHANGELOG.md").write_text(LOG.replace("## [Unreleased]\n\n", f"## [Unreleased]\n\n{entry}"))
    if other:
        (where / "work.py").write_text(other)


class RefreshTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        self.remote, self.work = root / "remote.git", root / "work"
        subprocess.run(["git", "init", "-q", "--bare", "-b", "main", str(self.remote)], check=True)
        subprocess.run(["git", "clone", "-q", str(self.remote), str(self.work)], check=True, capture_output=True)
        git(self.work, "config", "user.email", "t@t")
        git(self.work, "config", "user.name", "t")
        files(self.work, "1.2.3", 3, other="a = 0\n")
        self.commit("main", "base")

    def commit(self, branch, message):
        git(self.work, "add", "-A")
        git(self.work, "commit", "-qm", message)
        git(self.work, "push", "-q", "origin", f"HEAD:{branch}")

    def two_changes(self, branch_work=None, main_work=None):
        git(self.work, "checkout", "-qb", "change")
        files(self.work, "1.2.4", 4, "## [1.2.4] - 2026-12-02\n\n### Added\n\n- 가지의 것\n\n", branch_work)
        self.commit("change", "branch")
        git(self.work, "checkout", "-q", "main")
        files(self.work, "1.2.4", 4, "## [1.2.4] - 2026-12-03\n\n### Changed\n\n- 메인의 것\n\n", main_work)
        self.commit("main", "main")

    def shown(self, path):
        return git(self.work, "show", f"origin/change:{path}")

    def test_only_version_and_log_collide_so_the_branch_takes_the_next_version(self):
        self.two_changes()
        head = pr_refresh.refresh(self.work, "change", "2026-12-04")
        git(self.work, "fetch", "-q", "origin")
        self.assertEqual(head, git(self.work, "rev-parse", "origin/change").strip())
        self.assertIsNone(pr_refresh.refresh(self.work, "change"), "main is in it: no second merge, no second run of the checks")
        self.assertIn("VELODY_VERSION_NAME=1.2.5\nVELODY_VERSION_CODE=5\n", self.shown("gradle.properties"))
        self.assertIn('SERVER_VERSION = "1.2.5"', self.shown("backend/protocol.py"))
        log = self.shown("CHANGELOG.md")
        self.assertNotIn("<<<<<<<", log)
        self.assertLess(log.index("## [1.2.5] - 2026-12-04"), log.index("## [1.2.4] - 2026-12-03"))
        self.assertLess(log.index("- 가지의 것"), log.index("- 메인의 것"))
        self.assertEqual(log.count("- 가지의 것"), 1)
        git(self.work, "merge-base", "--is-ancestor", "origin/main", "origin/change")

    def test_code_that_collides_is_left_alone_and_nothing_is_pushed(self):
        self.two_changes("a = 1\n", "a = 2\n")
        before = git(self.work, "rev-parse", "origin/change")
        with self.assertRaisesRegex(pr_refresh.Unfit, "work.py"):
            pr_refresh.refresh(self.work, "change")
        git(self.work, "fetch", "-q", "origin")
        self.assertEqual(git(self.work, "rev-parse", "origin/change"), before)
        self.assertEqual(len(git(self.work, "worktree", "list").splitlines()), 1)

    def test_a_version_file_with_more_than_the_version_in_conflict_is_no_version_conflict(self):
        with self.assertRaises(pr_refresh.Unfit):
            pr_refresh._main_side('<<<<<<< HEAD\nSERVER_VERSION = "2"\nTIMEOUT = 1\n=======\nSERVER_VERSION = "3"\n>>>>>>> origin/main\n', ("SERVER_VERSION",))


if __name__ == "__main__":
    unittest.main()
