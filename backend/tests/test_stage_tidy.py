import os
import sys
import tempfile
import unittest
from pathlib import Path

from test_stage_sandbox import StageTest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/stage"))

import tidy

NOW = 2_000_000_000.0


class LeavingTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)

    def put(self, name: str, size: int, seen_days_ago: float, made_days_ago: float = 100) -> None:
        f = self.folder / name
        f.write_bytes(b"x" * size)
        os.utime(f, (NOW - seen_days_ago * tidy.DAY, NOW - made_days_ago * tidy.DAY))

    def leaving(self, days: float, room: float) -> list[str]:
        return sorted(f.name for f in tidy.leaving(self.folder, days, room, NOW))

    def test_what_nobody_has_seen_for_long_leaves(self) -> None:
        self.put("old.webp", 1, 61)
        self.put("loved.webp", 1, 2)
        self.put("new.webp", 1, 90, made_days_ago=1)  # made yesterday, not looked at yet
        self.assertEqual(self.leaving(60, 1000), ["old.webp"])

    def test_without_room_the_longest_unseen_leave_first(self) -> None:
        for days in (2, 3, 4, 5):
            self.put(f"{days}.webp", 10, days)
        self.assertEqual(self.leaving(60, 25), ["4.webp", "5.webp"])

    def test_what_belongs_together_stays_together(self) -> None:
        self.put("3d-a.glb", 10, 80)
        self.put("3d-a.png", 1, 3)
        self.put("3d-b.glb", 10, 80)
        self.put("3d-b.png", 1, 70)
        self.assertEqual(self.leaving(60, 1000), ["3d-b.glb", "3d-b.png"])

    def test_todays_things_stay_even_without_room(self) -> None:
        self.put("a.webm", 100, 0.2)
        self.put("b.webm", 100, 0.5)
        self.assertEqual(self.leaving(60, 50), [])


if __name__ == "__main__":
    unittest.main()
