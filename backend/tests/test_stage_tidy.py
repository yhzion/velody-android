import os
import sys
import tempfile
import unittest
from unittest import mock
from pathlib import Path

from test_stage_sandbox import StageTest, common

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

    def leaving(self, room: float = 1e12, hours: float = 0.0, by_use: bool = False) -> list[str]:
        return sorted(f.name for f in tidy.leaving(self.folder, room, NOW + hours * tidy.HOUR, by_use))

    def test_what_was_made_a_day_ago_leaves_however_often_it_is_opened(self) -> None:
        self.put("old.m4a", 1, 3 / 24, made_days_ago=25 / 24)
        self.put("new.m4a", 1, 3 / 24, made_days_ago=23 / 24)
        self.assertEqual(self.leaving(), ["old.m4a"])
        self.assertEqual(self.leaving(hours=2), ["new.m4a", "old.m4a"])

    def test_what_is_playing_or_on_a_screen_now_waits_until_that_is_over(self) -> None:
        self.put("playing.m4a", 1, 1 / 24, made_days_ago=30 / 24)
        self.assertEqual(self.leaving(), [])
        self.assertEqual(self.leaving(hours=1.5), ["playing.m4a"])

    def test_her_own_songs_leave_when_nobody_has_opened_them_for_a_day(self) -> None:
        self.put("old.webp", 1, 25 / 24)
        self.put("loved.webp", 1, 0.5)
        self.put("new.webp", 1, 23 / 24, made_days_ago=23 / 24)  # made and not opened for less than a day
        self.assertEqual(self.leaving(by_use=True), ["old.webp"])

    def test_dances_are_never_touched(self) -> None:
        for folder, _, _ in tidy.FOLDERS:
            self.assertFalse((tidy.DATA / "dances").is_relative_to(folder), folder)

    def test_the_pattern_library_is_not_part_of_any_temporary_folder(self) -> None:
        for folder, _, _ in tidy.FOLDERS:
            self.assertFalse(common.TILES.is_relative_to(folder), folder)

    def test_only_the_overnight_round_reclassifies_patterns(self) -> None:
        with mock.patch.object(tidy, 'FOLDERS', ()), mock.patch('tile_index.review', return_value=(1, 0)) as review:
            for hour in (2, 3, 4, 15):
                with mock.patch.object(tidy.time, 'localtime', return_value=mock.Mock(tm_hour=hour)):
                    tidy.main()
                self.assertEqual(review.call_count, int(hour >= 3))

    def test_time_passes_and_the_rest_leaves(self) -> None:
        self.put("a.webp", 1, 20 / 24, made_days_ago=20 / 24)
        self.assertEqual(self.leaving(), [])
        self.assertEqual(self.leaving(hours=5), ["a.webp"])

    def test_without_room_the_longest_unopened_leave_first(self) -> None:
        for hours in (5, 6, 7, 8):
            self.put(f"{hours}.webp", 10, hours / 24, made_days_ago=hours / 24)
        self.assertEqual(self.leaving(room=25), ["7.webp", "8.webp"])

    def test_what_was_opened_in_the_last_hour_stays_even_without_room(self) -> None:
        self.put("a.webp", 100, 0.2 / 24)
        self.put("b.webp", 100, 0.5 / 24)
        self.assertEqual(self.leaving(room=50), [])

    def test_the_files_of_one_thing_stay_together(self) -> None:
        self.put("3d-a.glb", 10, 30 / 24, made_days_ago=30 / 24)
        self.put("3d-a.png", 1, 3 / 24, made_days_ago=3 / 24)
        self.put("3d-b.glb", 10, 30 / 24, made_days_ago=30 / 24)
        self.put("3d-b.png", 1, 25 / 24, made_days_ago=25 / 24)
        self.assertEqual(self.leaving(), ["3d-b.glb", "3d-b.png"])

    def test_a_songs_folder_leaves_as_a_whole(self) -> None:
        for name in ("song.m4a", "vocals.wav", "parts/drums.wav"):
            f = self.folder / "20261222-131400" / name
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_bytes(b"x")
            os.utime(f, (NOW - 25 * tidy.HOUR,) * 2)
        self.put("song.beats.json", 1, 3 / 24, made_days_ago=3 / 24)
        self.assertEqual(self.leaving(), ["drums.wav", "song.m4a", "vocals.wav"])

    def test_a_missing_folder_has_nothing_to_take(self) -> None:
        self.assertEqual(tidy.leaving(self.folder / "nowhere", 1, NOW), [])


if __name__ == "__main__":
    unittest.main()
