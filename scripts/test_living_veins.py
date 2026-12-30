"""Exercise read-only audits without building or spawning a simulation."""
from pathlib import Path
import re
import runpy
import subprocess
import unittest
from unittest.mock import patch


HERE = Path(__file__).resolve().parent
TOOLS = runpy.run_path(str(HERE / "living-veins.py"))
STOCK = HERE.parent / "data"


class Living(unittest.TestCase):
    def test_original_body_and_separate_starts(self):
        scene = (STOCK / "range-living-veins.ron").read_text(encoding="utf-8")
        body = bytes.fromhex(re.search(r'voxels:\s*Some\(\s*"([a-f0-9]+)"', scene)[1])
        TOOLS["audit_body"](body)
        self.assertTrue(TOOLS["checked_body"](scene, body) == scene)
        for x in (852, 880, 881, 882):
            TOOLS["audit_field"](scene, STOCK, x)
        with self.assertRaises(AssertionError):
            TOOLS["audit_field"](scene, STOCK, 1032)

    def test_checked_scene_goes_to_stdin_with_exact_bytes(self):
        raw = "// Поле\r\n(ore_lenses:Some((seed:123)),)\r\n"
        with patch("subprocess.run") as invoke:
            TOOLS["physical_audit"](raw, STOCK, Path(__file__), 882)
            invoke.assert_called_once_with(
                [str(Path(__file__).resolve()), "--living", "-", "--stock", str(STOCK.resolve()),
                 "--base-x", "882"], input=raw.encode("utf-8"), check=True)
        with patch("subprocess.run", side_effect=subprocess.CalledProcessError(1, ["check"])):
            with self.assertRaises(subprocess.CalledProcessError):
                TOOLS["physical_audit"](raw, STOCK, Path(__file__))


if __name__ == "__main__":
    unittest.main()
