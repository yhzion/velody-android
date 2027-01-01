"""The quick 3D maker from Apple's research model is opt-in: its install refuses without the license being accepted, nothing
else enables it, and its unit is not among the units that a roll installs."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
INSTALL = ROOT / "tools/flito/install.sh"


class OptIn(unittest.TestCase):
    def test_the_install_refuses_without_the_license_and_does_nothing(self) -> None:
        with tempfile.TemporaryDirectory() as home:
            env = {k: v for k, v in os.environ.items() if k != "FLITO_LICENSE"} | {"HOME": home}
            done = subprocess.run(["bash", str(INSTALL)], env=env, capture_output=True, text=True, timeout=60)
            self.assertNotEqual(done.returncode, 0)
            self.assertIn("research purposes only", done.stderr)
            self.assertEqual(sorted(p.name for p in Path(home).iterdir()), [], "nothing may be written before the license is accepted")

    def test_nothing_in_the_install_enables_or_starts_the_unit(self) -> None:
        for line in INSTALL.read_text().splitlines():
            command = line.strip()
            if command.startswith(("#", "echo", "cat")):
                continue
            self.assertFalse("systemctl" in command and ("enable" in command or "start" in command), command)

    def test_the_unit_is_not_in_a_folder_that_a_roll_installs(self) -> None:
        self.assertTrue((ROOT / "tools/flito/velody-flito.service").is_file())
        for folder in ("deploy/systemd", "tools/systemd"):
            self.assertFalse((ROOT / folder / "velody-flito.service").exists(), folder)


if __name__ == "__main__":
    unittest.main()
