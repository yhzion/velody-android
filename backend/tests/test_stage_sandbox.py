"""The stage on a machine that has nothing: an empty home, no fonts, no network, no model, no helper program.

The other test_stage_* files take their modules and their base class from here, so that nothing they do can reach the
files or services of the workstation the tests happen to run on.
"""
import atexit
import importlib
import logging
import os
import shutil
import site
import subprocess
import sys
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest import mock

import apart  # noqa: F401 (whoever has bound the stage to the live data already gets no further)

STAGE = Path(__file__).resolve().parents[1] / "stage"
HOME = Path(tempfile.mkdtemp(prefix="velody-stage-"))
atexit.register(shutil.rmtree, HOME, ignore_errors=True)
TOKEN = "the-right-token"
(HOME / ".config/velody").mkdir(parents=True)
(HOME / ".config/velody/gateway.token").write_text(TOKEN + "\n")
ALONE = {"HOME": str(HOME), "CUE_DATA": str(HOME / "stage")}
SCRIPTS = {"align", "analyze", "dance_watch", "depth", "palate"}  # run by songs.py, taste.py and painter.py in environments of their own, never imported

sys.path.insert(0, str(STAGE))
with mock.patch.dict(os.environ, ALONE):
    import common  # noqa: F401 (imported here so that it binds to the empty home)
    import cues  # noqa: F401 (imported here so that it binds to the empty home)
    import director  # noqa: F401 (imported here so that it binds to the empty home)
    import lookup  # noqa: F401 (imported here so that it binds to the empty home)
    import model_choice
    import painter  # noqa: F401 (imported here so that it binds to the empty home)
    import song_concept


# No model and no painter answers. Until 2026-12-27 whatever was not stood in for asked the real ones, and so did work on a thread of its own that outlived its test:
# models at his expense, and test pictures among the real ones.
SERVICES = {"model_choice": ("BASE_URL", "CHAT_URL"), "models": ("CHAT_URL",), "painter": ("PAINTER",), "solids": ("URL",), "vectors": ("SERVICE",), "songs": ("SINGER",),
            "eyes": ("EYES_URL", "REALITY_URL"), "dance_judge": ("URL",)}
with mock.patch.dict(os.environ, ALONE):
    for _port, (_module, _names) in enumerate(SERVICES.items(), 1):  # nobody listens there, and a test can still tell one service from another
        for _name in _names:
            setattr(importlib.import_module(_module), _name, f"http://127.0.0.1:{_port}")


class StageTest(unittest.TestCase):
    """Every way out leads to `internet` and `program`, which answer nothing until a test says otherwise."""

    def setUp(self) -> None:
        self.internet = mock.Mock(side_effect=urllib.error.URLError("no network in tests"))
        self.program = mock.Mock(side_effect=FileNotFoundError("no programs in tests"))
        for patch in (mock.patch.dict(os.environ, ALONE), mock.patch("urllib.request.urlopen", self.internet),
                      mock.patch("subprocess.run", self.program), mock.patch("subprocess.Popen", self.program),
                      mock.patch.object(song_concept, "look_up", return_value=song_concept.Evidence()),
                      mock.patch.object(model_choice, "PATH", HOME / ".config/velody/models.json")):  # another test may have imported it before
            patch.start()
            self.addCleanup(patch.stop)
        logging.disable(logging.CRITICAL)
        self.addCleanup(logging.disable, logging.NOTSET)


class ImportTest(unittest.TestCase):
    def test_every_module_can_be_imported_with_nothing_around(self) -> None:
        guard = ("import sys\n"
                 "def watch(event, args):\n"
                 "    if event in ('socket.connect', 'subprocess.Popen'): raise SystemExit(f'{event} at import')\n"
                 "sys.addaudithook(watch)\n"
                 f"sys.path[:0] = [{str(STAGE)!r}, {str(STAGE.parent)!r}]\n"
                 "import ")
        for module in sorted({f.stem for f in STAGE.glob("*.py")} - SCRIPTS):
            with self.subTest(module), tempfile.TemporaryDirectory() as home:
                env = {"HOME": home, "PATH": os.environ["PATH"], "PYTHONUSERBASE": site.getuserbase()}
                done = subprocess.run([sys.executable, "-c", guard + module], env=env, capture_output=True, text=True, timeout=60)
                self.assertEqual(done.returncode, 0, done.stderr[-600:])


if __name__ == "__main__":
    unittest.main()
