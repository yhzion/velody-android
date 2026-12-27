"""The page of the stage in the states that nobody planned, on the real page in a browser (tools/stage/pageguard.mjs): graphics taken away, a cue that leaves while it is replaced."""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[2] / "tools/stage"
BROWSER = re.search(r"executablePath: '([^']+)'", (TOOLS / "page.mjs").read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class PageGuardTest(unittest.TestCase):
    def scenario(self, name: str) -> None:
        run = subprocess.run(["node", "--no-warnings", str(TOOLS / "pageguard.mjs"), name], capture_output=True, text=True, timeout=120)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

    def test_a_canvas_that_has_lost_its_graphics_is_not_seen(self) -> None:
        """1.1.1: the browser paints a canvas without its picture white, over everything beneath it; her body and the 3D things had to be hidden then."""
        self.scenario("lost")

    def test_a_page_that_has_lost_her_body_gets_it_back_by_itself(self) -> None:
        """1.1.2: after a crash of the graphics the browser gives them to this page again only for a new page; waiting does not bring her back."""
        self.scenario("revive")

    def test_a_cue_that_leaves_is_not_kept_in_the_page(self) -> None:
        """1.1.1: lyrics that had left stayed in the page, unseen, and piled up in memory while a song played."""
        self.scenario("leaving")


if __name__ == "__main__":
    unittest.main()
