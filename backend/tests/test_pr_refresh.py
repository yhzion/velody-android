import subprocess
import sys
import tempfile
import tomllib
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

    def ledgers(self, base, branch, main):
        """The same file of the ledger at the start, on the branch and on main."""
        path = self.work / "guards/incidents/h.toml"
        path.parent.mkdir(parents=True)
        path.write_text(base)
        self.commit("main", "ledger")
        git(self.work, "checkout", "-qb", "change")
        files(self.work, "1.2.4", 4, "## [1.2.4] - 2026-12-02\n\n### Fixed\n\n- 가지의 것\n\n")
        path.write_text(branch)
        self.commit("change", "branch")
        git(self.work, "checkout", "-q", "main")
        files(self.work, "1.2.4", 4, "## [1.2.4] - 2026-12-03\n\n### Fixed\n\n- 메인의 것\n\n")
        path.write_text(main)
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

    def test_what_it_added_to_the_ledger_of_failures_gets_the_new_version_too(self):
        def entry(version, says):
            return f'[[incident]]\nfixed = "{version}"\nsays = "{says}"\n[incident.replant]\nold = "x"\n'

        first, ours, theirs = entry("1.2.3", "처음"), entry("1.2.4", "가지의 것"), entry("1.2.4", "메인의 것")
        for name, base, branch, main in (("both at the end", first, f"{first}\n{ours}", f"{first}\n{theirs}"), ("no collision", first + "\n# a\n# b\n# c\n" + first.replace("처음", "둘째"),
                                          f"{ours}\n" + first + "\n# a\n# b\n# c\n" + first.replace("처음", "둘째"), first + "\n# a\n# b\n# c\n" + first.replace("처음", "둘째") + f"\n{theirs}")):
            with self.subTest(name):
                if name != "both at the end":
                    self.setUp()
                self.ledgers(base, branch, main)
                pr_refresh.refresh(self.work, "change", "2026-12-04")
                git(self.work, "fetch", "-q", "origin")
                found = {one["says"]: one["fixed"] for one in tomllib.loads(self.shown("guards/incidents/h.toml"))["incident"]}
                self.assertEqual((found["가지의 것"], found["메인의 것"], found["처음"]), ("1.2.5", "1.2.4", "1.2.3"))

    def test_an_older_entry_that_both_have_changed_is_left_to_the_implementer(self):
        first = '[[incident]]\nfixed = "1.2.3"\nsays = "처음"\n'
        self.ledgers(first, first.replace("처음", "가지"), first.replace("처음", "메인"))
        with self.assertRaisesRegex(pr_refresh.Unfit, "older entries"):
            pr_refresh.refresh(self.work, "change")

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
