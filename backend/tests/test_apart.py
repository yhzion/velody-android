import os
import shutil
import socket
import sqlite3
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import apart


class ApartTest(unittest.TestCase):
    """The barrier itself, before a folder of its own that stands for the live data."""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.live, self.beside = Path(folder.name) / "live", Path(folder.name) / "live-beside"
        for at in (self.live, self.beside):
            (at / "materials").mkdir(parents=True)
            (at / "materials/fox.webp").write_text("a picture")
        noted = list(apart.REACHED)
        self.addCleanup(lambda: apart.REACHED.__setitem__(slice(None), noted))  # what is tried here is no failure of the run
        watched = mock.patch.object(apart, "LIVE", (str(self.live),))
        watched.start()
        self.addCleanup(watched.stop)

    def tries(self, at: Path) -> dict:
        fox = at / "materials/fox.webp"
        folder = os.open(at / "materials", os.O_RDONLY)
        self.addCleanup(os.close, folder)
        return {"clear up": lambda: [f.unlink() for f in (at / "materials").iterdir()], "write": lambda: fox.write_text("another"), "append": lambda: fox.open("a"), "new": lambda: (at / "new").touch(),
                "rename": lambda: fox.rename(at / "away"), "move in": lambda: os.replace(__file__ + ".none", fox), "folder": lambda: (at / "folder").mkdir(), "tree": lambda: shutil.rmtree(at / "materials"),
                "by its folder": lambda: os.unlink("fox.webp", dir_fd=folder), "database": lambda: sqlite3.connect(at / "index.db")}

    def test_nothing_can_be_changed_in_the_live_data(self) -> None:
        for name, act in self.tries(self.live).items():
            with self.subTest(name):
                before = len(apart.REACHED)
                with self.assertRaises(PermissionError):
                    act()
                self.assertGreater(len(apart.REACHED), before, "the code under test may swallow the error: the run has to know")
                self.assertIn("test_apart.py", apart.REACHED[-1])
        self.assertEqual({str(f.relative_to(self.live)): f.read_text() for f in self.live.rglob("*") if f.is_file()}, {"materials/fox.webp": "a picture"})

    def test_it_can_be_read_and_what_lies_beside_it_can_be_changed(self) -> None:
        before = len(apart.REACHED)
        self.assertEqual((self.live / "materials/fox.webp").read_text(), "a picture")
        (self.beside / "materials/fox.webp").write_text("mine")
        shutil.rmtree(self.beside)
        self.assertEqual(len(apart.REACHED), before)

    def test_no_live_service_is_there_and_one_of_the_tests_own_is(self) -> None:
        with self.assertRaises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", 8188), 1)
        self.assertIn("8188", apart.REACHED[-1])
        with socket.create_server(("127.0.0.1", 0)) as own:
            socket.create_connection(own.getsockname(), 1).close()


if __name__ == "__main__":
    unittest.main()
