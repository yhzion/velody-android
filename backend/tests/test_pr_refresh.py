import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import pr_refresh

FIRST = "Show connection status."
OURS = "Reconnect from Settings."
THEIRS = "Check your network."
LOG = f"# Changelog\n\n## [Unreleased]\n\n## [1.2.3] - 2026-12-01\n\n### Changed\n\n- {FIRST}\n"
BRANCH = f"## [1.2.4] - 2026-12-02\n\n### Added\n\n- {OURS}\n\n"
MAIN = f"## [1.2.4] - 2026-12-03\n\n### Changed\n\n- {THEIRS}\n\n"
KOREAN = {FIRST: "연결 상태를 표시합니다.", OURS: "설정에서 다시 연결하세요.", THEIRS: "네트워크 연결을 확인하세요.", "Create a workspace.": "작업 공간을 만드세요."}


def git(where, *args):
    return subprocess.run(["git", "-C", str(where), *args], check=True, capture_output=True, text=True).stdout


def files(where, version, code, entry="", other=None):
    (where / "gradle.properties").write_text(f"a=1\nVELODY_VERSION_NAME={version}\nVELODY_VERSION_CODE={code}\n")
    (where / "backend").mkdir(exist_ok=True)
    (where / "backend/protocol.py").write_text(f'X = 1\nSERVER_VERSION = "{version}"\n')
    (where / "CHANGELOG.md").write_text(LOG.replace("## [Unreleased]\n\n", f"## [Unreleased]\n\n{entry}"))
    notes = where / pr_refresh.NOTES
    notes.parent.mkdir(exist_ok=True)
    notes.write_text(json.dumps({line[2:]: KOREAN[line[2:]] for line in (LOG + entry).splitlines() if line.startswith("- ")}))
    if other:
        (where / "work.py").write_text(other)


class RefreshTest(unittest.TestCase):
    def setUp(self):
        isolated = mock.patch.dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)
        isolated.start()
        self.addCleanup(isolated.stop)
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
        files(self.work, "1.2.4", 4, BRANCH, branch_work)
        self.commit("change", "branch")
        git(self.work, "checkout", "-q", "main")
        files(self.work, "1.2.4", 4, MAIN, main_work)
        self.commit("main", "main")

    def ledgers(self, base, branch, main):
        """The same file of the ledger at the start, on the branch and on main."""
        path = self.work / "guards/incidents/h.toml"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(base)
        self.commit("main", "ledger")
        git(self.work, "checkout", "-qb", "change")
        files(self.work, "1.2.4", 4, BRANCH.replace("### Added", "### Fixed"))
        path.write_text(branch)
        self.commit("change", "branch")
        git(self.work, "checkout", "-q", "main")
        files(self.work, "1.2.4", 4, MAIN.replace("### Changed", "### Fixed"))
        path.write_text(main)
        self.commit("main", "main")

    def shown(self, path):
        return git(self.work, "show", f"origin/change:{path}")

    def assert_left(self):
        before = git(self.remote, "rev-parse", "change")
        with self.assertRaises(pr_refresh.Unfit):
            pr_refresh.refresh(self.work, "change", "2026-12-04")
        self.assertEqual(git(self.remote, "rev-parse", "change"), before)

    def test_only_version_and_log_collide_so_the_branch_takes_the_next_version(self):
        self.two_changes()
        git(self.work, "checkout", "-q", "change")
        (self.work / "guards/updates.py").write_text("raise RuntimeError('PR code ran')\n")
        self.commit("change", "change the guard on the branch")
        head = pr_refresh.refresh(self.work, "change", "2026-12-04")
        git(self.work, "fetch", "-q", "origin")
        self.assertEqual(head, git(self.work, "rev-parse", "origin/change").strip())
        self.assertIsNone(pr_refresh.refresh(self.work, "change"), "main is in it: no second merge")
        self.assertIn("VELODY_VERSION_NAME=1.2.5\nVELODY_VERSION_CODE=5\n", self.shown("gradle.properties"))
        self.assertIn('SERVER_VERSION = "1.2.5"', self.shown("backend/protocol.py"))
        log = self.shown("CHANGELOG.md")
        self.assertNotIn("<<<<<<<", log)
        self.assertLess(log.index("## [1.2.5] - 2026-12-04"), log.index("## [1.2.4] - 2026-12-03"))
        self.assertLess(log.index(f"- {OURS}"), log.index(f"- {THEIRS}"))
        self.assertEqual(log.count(f"- {OURS}"), 1)
        self.assertEqual(json.loads(self.shown(pr_refresh.NOTES)), {key: KOREAN[key] for key in (FIRST, OURS, THEIRS)})
        git(self.work, "merge-base", "--is-ancestor", "origin/main", "origin/change")

    def test_a_conflict_cannot_hide_a_duplicate_translation_behind_the_last_value(self):
        self.two_changes()
        git(self.work, "checkout", "-q", "change")
        notes = self.work / pr_refresh.NOTES
        notes.write_text(f'{{"{OURS}":"이전 안내입니다.",' + notes.read_text()[1:])
        self.commit("change", "ambiguous translation")
        self.assert_left()

    def test_a_conflict_cannot_overwrite_an_existing_translation(self):
        self.two_changes()
        path = self.work / pr_refresh.NOTES
        notes = json.loads(path.read_text())
        path.write_text(json.dumps(notes | {FIRST: "연결 상태를 확인하세요."}))
        self.commit("main", "change an earlier translation too")
        self.assert_left()

    def test_a_stale_main_card_cannot_be_hidden_under_the_new_release(self):
        self.two_changes()
        files(self.work, "1.2.4", 4)
        self.commit("main", "lost the current release")
        self.assert_left()

    def test_a_shared_new_entry_cannot_be_silently_dropped_from_the_branch(self):
        self.two_changes()
        git(self.work, "checkout", "-q", "change")
        files(self.work, "1.2.4", 4, BRANCH + f"- {THEIRS}\n\n")
        self.commit("change", "another entry with the same translation key as main")
        self.assert_left()

    def test_a_clean_merge_cannot_publish_an_untranslated_change(self):
        git(self.work, "checkout", "-qb", "change")
        files(self.work, "1.2.4", 4, BRANCH)
        (self.work / pr_refresh.NOTES).write_text(git(self.work, "show", f"main:{pr_refresh.NOTES}"))
        self.commit("change", "missing translation")
        git(self.work, "checkout", "-q", "main")
        (self.work / "work.py").write_text("a = 1\n")
        self.commit("main", "independent change")
        self.assert_left()

    def test_having_main_is_not_enough_with_a_broken_or_stale_card(self):
        git(self.work, "checkout", "-qb", "change")
        files(self.work, "1.2.4", 4, BRANCH)
        path = self.work / pr_refresh.NOTES
        notes = json.loads(path.read_text())
        for problem, text in (
            ("malformed", "{"),
            ("wrong shape", "[]"),
            ("missing entry", json.dumps({FIRST: KOREAN[FIRST]})),
            ("not translated", json.dumps(notes | {OURS: OURS})),
            ("stale entry", json.dumps(notes | {THEIRS: KOREAN[THEIRS]})),
            ("missing file", None),
        ):
            with self.subTest(problem):
                if text is None:
                    path.unlink()
                else:
                    path.write_text(text)
                self.commit("change", problem)
                self.assert_left()

    def test_having_main_still_requires_one_current_release_with_its_own_entries(self):
        git(self.work, "checkout", "-qb", "change")
        for entry in ("## [1.2.4]\n\n### Added\n\n", BRANCH + "## [1.2.4]\n\n", BRANCH + f"  - {OURS}\n\n"):
            with self.subTest(entry):
                files(self.work, "1.2.4", 4, entry)
                self.commit("change", "incomplete or ambiguous release")
                self.assert_left()

    def test_a_changed_pr_or_main_is_not_published_under_the_old_approval(self):
        self.two_changes()
        before = git(self.work, "rev-parse", "origin/change").strip()
        with self.assertRaisesRegex(pr_refresh.Unfit, "head changed"):
            pr_refresh.refresh(self.work, "change", expected_head=git(self.work, "rev-parse", "origin/main").strip())
        change_log = pr_refresh.change_log

        def another_merge(*args):
            files(self.work, "1.2.5", 5, "## [1.2.5] - 2026-12-04\n\n### Added\n\n- Create a workspace.\n\n" + MAIN)
            self.commit("main", "another worker landed")
            return change_log(*args)

        with mock.patch.object(pr_refresh, "change_log", another_merge), self.assertRaisesRegex(pr_refresh.Unfit, "changed during refresh"):
            pr_refresh.refresh(self.work, "change", expected_head=before)
        self.assertEqual(git(self.remote, "rev-parse", "change").strip(), before)
        after = pr_refresh.refresh(self.work, "change", expected_head=before)
        self.assertEqual(git(self.remote, "rev-parse", "change").strip(), after)
        self.assertIn("VELODY_VERSION_NAME=1.2.6\nVELODY_VERSION_CODE=6", self.shown("gradle.properties"))
        self.assertIn('SERVER_VERSION = "1.2.6"', self.shown("backend/protocol.py"))
        self.assertIn("## [1.2.6]", self.shown("CHANGELOG.md"))

    def test_a_branch_that_has_main_cannot_keep_a_stale_code_server_or_log(self):
        git(self.work, "checkout", "-qb", "change")
        for path in ("gradle.properties", "backend/protocol.py", "CHANGELOG.md"):
            with self.subTest(path=path):
                files(self.work, "1.2.4", 4, BRANCH)
                file = self.work / path
                file.write_text(file.read_text().replace("CODE=4", "CODE=3") if path == "gradle.properties" else git(self.work, "show", f"main:{path}"))
                self.commit("change", path)
                with self.assertRaisesRegex(pr_refresh.Unfit, "expected 1.2.4"):
                    pr_refresh.refresh(self.work, "change")

    def test_what_it_added_to_the_ledger_of_failures_gets_the_new_version_too(self):
        def entry(version, says):
            return f'[[incident]]\nfixed = "{version}"\nsays = "{says}"\n[incident.replant]\nold = "x"\n'

        first, ours, theirs = entry("1.2.3", FIRST), entry("1.2.4", OURS), entry("1.2.4", THEIRS)
        for name, base, branch, main in (
            ("both at the end", first, f"{first}\n{ours}", f"{first}\n{theirs}"),
            (
                "no collision",
                first + "\n# a\n# b\n# c\n" + first.replace(FIRST, "Second"),
                f"{ours}\n" + first + "\n# a\n# b\n# c\n" + first.replace(FIRST, "Second"),
                first + "\n# a\n# b\n# c\n" + first.replace(FIRST, "Second") + f"\n{theirs}",
            ),
        ):
            with self.subTest(name):
                if name != "both at the end":
                    self.setUp()
                self.ledgers(base, branch, main)
                pr_refresh.refresh(self.work, "change", "2026-12-04")
                git(self.work, "fetch", "-q", "origin")
                found = {one["says"]: one["fixed"] for one in tomllib.loads(self.shown("guards/incidents/h.toml"))["incident"]}
                self.assertEqual((found[OURS], found[THEIRS], found[FIRST]), ("1.2.5", "1.2.4", "1.2.3"))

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
        with self.assertRaises(pr_refresh.Unfit):
            pr_refresh._main_side("<<<<<<< HEAD\nSERVER_VERSION_POLICY = 1\n=======\nSERVER_VERSION_POLICY = 2\n>>>>>>> main\n", ("SERVER_VERSION",))


if __name__ == "__main__":
    unittest.main()
