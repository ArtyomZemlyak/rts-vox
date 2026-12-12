import copy
import json
from pathlib import Path
import runpy
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]
studio = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
compile_scene = studio["compile_scene"]
mask_terrain = studio["mask_terrain"]
terrain_cells = studio["terrain_cells"]


class AssetStudioTests(unittest.TestCase):
    def setUp(self):
        self.spec = json.loads((ROOT / "data/asset-studio/quarry.json").read_text(encoding="utf-8"))

    def test_compiles_all_four_kinds_deterministically(self):
        scene = compile_scene(self.spec)
        self.assertEqual(scene, compile_scene(json.loads(json.dumps(self.spec))))
        self.assertIn("heightfield: Some(", scene)
        self.assertIn("(kind:Tank, at:(218,80,303)", scene)
        self.assertIn("(kind:Base, at:(323,80,302)", scene)
        self.assertIn("(min:(139,80,313),max:(169,88,343),material:6)", scene)

    def test_protects_every_sample_outside_mask_and_ignores_candidate_placements(self):
        candidate = copy.deepcopy(self.spec)
        candidate["terrain"]["legend"]["."] = [125, "grass"]
        candidate["assets"].clear()
        mask = ["0" * 16] * 16
        mask[6] = "0000100000000000"
        merged = mask_terrain(self.spec, candidate, mask)
        _, before = terrain_cells(self.spec["terrain"])
        _, after = terrain_cells(merged["terrain"])
        self.assertEqual(merged["assets"], self.spec["assets"])
        self.assertEqual(after[6][4], [125, "grass"])
        self.assertEqual([(x, z) for z in range(16) for x in range(16)
                          if before[z][x] != after[z][x]], [(4, 6)])

    def test_rejects_fractional_object_scale(self):
        self.spec["assets"][2]["scale"] = 1.5
        with self.assertRaisesRegex(ValueError, "object scale"):
            compile_scene(self.spec)

    def test_authored_unit_can_specify_finish_scale_and_loadout(self):
        unit = self.spec["assets"][0]
        unit.update(cell_mm=200, loadout="Annihilation")
        unit["parts"][0]["finish"] = "Rubber"
        scene = compile_scene(self.spec)
        self.assertIn("cell_mm:Some(200)", scene)
        self.assertIn("weapon:Some(Annihilation)", scene)
        self.assertIn("role:Armour,finish:Some(Rubber)", scene)
        unit["cell_mm"] = 150
        with self.assertRaisesRegex(ValueError, "100 or 200 mm"):
            compile_scene(self.spec)

    def test_failed_validation_does_not_replace_scene(self):
        publish = studio["publish"]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "scene.ron"
            path.write_text("previous")
            with patch.object(sys.modules["subprocess"], "run", side_effect=ValueError("rejected")):
                with self.assertRaisesRegex(ValueError, "rejected"):
                    publish(path, "candidate", "checker")
            self.assertEqual(path.read_text(), "previous")
            self.assertEqual(list(path.parent.iterdir()), [path])

    def test_baked_kilometre_dimensions_and_layer_validation(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            spec = {
                "version": 2, "ground": 256, "ceiling": 832, "focus": [5000, 5000],
                "terrain": {"cell": 10, "samples": 1000, "elevation": "height.r16", "materials": "material.u8"},
            }
            count = 1000 * 1000
            (path / "height.r16").write_bytes(struct.pack("<H", 256) * count)
            (path / "material.u8").write_bytes(bytes([7]) * count)
            scene = compile_scene(spec, path)
            self.assertIn("size: (10000,832,10000)", scene)
            self.assertIn('packed: "' + '1007' * count + '"', scene)
            (path / "material.u8").write_bytes(bytes([7]) * (count - 1))
            with self.assertRaisesRegex(ValueError, "1000000 bytes"):
                compile_scene(spec, path)


if __name__ == "__main__":
    unittest.main()
