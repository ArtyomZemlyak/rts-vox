"""A shared map editor only suggests commands relative to its checkout."""
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from scripts import studio_world_cli as studio


class Examples(unittest.TestCase):
    def test_history_with_spaced_paths_and_reserved_destinations(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            for name in ("map", "map-next", "ford-check"):
                (root / "out" / name).mkdir(parents=True)
            (root / "out/world-layout.json").touch()
            with patch.object(studio, "ROOT", root):
                args = SimpleNamespace(scene=root / "out/map/scene.ron",
                                       owners=root / "data/Все сборки.json",
                                       base=root / "data/Мир 2.ron")
                hints = studio.examples(args)
                self.assertEqual(hints["mapTarget"], "out/map-next-2")
                self.assertEqual(hints["fordTarget"], "out/ford-check-next")
                self.assertEqual(hints["layoutTarget"], "out/world-layout-next.json")
                self.assertEqual(hints["layoutSource"], '--scene "out/map/scene.ron" '
                                 '--owners "data/Все сборки.json" --base "data/Мир 2.ron"')
                command = hints["buildExample"]
                self.assertEqual(command.count("__PLAN__"), 1)
                for flag in ['--scene "out/map/scene.ron"', '--base "data/Мир 2.ron"',
                             '--owners "data/Все сборки.json"', '--out "out/map-next-2"']:
                    self.assertIn(flag, command)
                self.assertNotIn(str(root), command)
                self.assertTrue(hints["verifyExample"].endswith('"out/map-next-2"'))

    def test_external_paths_and_shell_metacharacters_get_the_neutral_template(self):
        for value in ["$map", "%name%", "x;exit", "__PLAN__", "a&b", "x!a!", "a\u0060x"]:
            self.assertFalse(studio.examples(SimpleNamespace(scene=studio.ROOT / value)))
        self.assertFalse(studio.examples(SimpleNamespace(scene=studio.ROOT.parent / "private.ron")))


if __name__ == "__main__":
    unittest.main()
