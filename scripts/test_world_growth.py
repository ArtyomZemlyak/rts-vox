"""An artist may alter only ground colour and herb cover with the two masks."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np

if __package__:
    from . import world_growth as growth
    from .test_world_survey import sample_map
else:
    import world_growth as growth
    from test_world_survey import sample_map

ws, wb = growth.ws, growth.wb


class Growth(unittest.TestCase):
    def test_water_stone_roads_and_concrete_stay_exact(self):
        terrain = sample_map()
        terrain.water[0] = 278
        terrain.water[12, 12:18] = 274
        terrain.mat[1] = 6
        terrain.mat[2] = 8
        layers = ws.compile_layers(terrain)
        layers[5, 3, :, 2] = 255
        layers[1, 4, :, 0] = 110
        layers[4, 5, :, 1] = 235
        layers[0, 6, :, 0] = 245
        copy = layers.copy()
        digest = wb.physical_digest(terrain)
        for season in growth.SEASONS:
            fields = growth.growth(terrain, layers, season)
            self.assertEqual(set(fields), {"grass", "moisture"})
            for field, a in fields.items():
                target = layers[2, :, :, ws.LAYERS[2].index(field)]
                self.assertTrue(((0 <= a) & (a <= 1)).all())
                values = np.rint(a*255).astype("u1")
                np.testing.assert_array_equal(values[:7], target[:7])
                self.assertTrue(np.any(target[7:] != values[7:]))
        self.assertEqual(digest, wb.physical_digest(terrain))
        np.testing.assert_array_equal(layers, copy)
        with self.assertRaises(ValueError):
            growth.growth(terrain, layers, "typo")

    def test_dry_grass_prefers_a_sheltered_gully_over_exposed_soil(self):
        terrain = sample_map()
        layers = ws.compile_layers(terrain)
        layers[2, :, :, 0] = 133
        layers[2, :, :, 2] = 100
        layers[1, :, 20:, 2] = 200
        layers[4, :, 20:, 3] = 200
        dry = growth.growth(terrain, layers, "dry")
        spring = growth.growth(terrain, layers, "spring")
        for field in ("moisture", "grass"):
            self.assertGreater(dry[field][:, -6:].mean(), dry[field][:, :6].mean())
            self.assertGreater(spring[field][:, :6].mean(), dry[field][:, :6].mean())

    def test_masks_are_reproducible_and_painted_data_is_not_overwritten(self):
        with TemporaryDirectory() as tmp:
            scene = Path(tmp) / "map.ron"
            scene.write_bytes(b"fixture")
            terrain = sample_map()
            # A flat dry plain has no moisture remaining to redistribute.
            terrain.water[9, 15:20] = 274
            out = Path(tmp) / "dry"
            with patch.object(ws, "sample", return_value=terrain), patch.object(wb.subprocess, "run"):
                growth.build(scene, out, "dry", sampler=scene)
                growth.build(scene, out, "dry", sampler=scene, verify=True)
                layers = ws.compile_layers(terrain)
                expected = layers.copy()
                masks = wb.read_masks(out/"generated", terrain.height.shape)
                wb.apply_masks(expected, masks)
                different = np.any(expected != layers, axis=(1, 2))
                self.assertEqual(np.argwhere(different).tolist(), [[2, 0], [2, 2]])
                self.assertEqual((out/wb.PACK).read_bytes(), ws.encode(terrain, expected))
                with self.assertRaisesRegex(ValueError, "separate"):
                    growth.build(scene, out, "spring", sampler=scene)
                art = out/"generated/grass.png"
                art.write_bytes(b"edited")
                with self.assertRaisesRegex(ValueError, "local changes"):
                    growth.build(scene, out, "dry", sampler=scene)
                with self.assertRaisesRegex(ValueError, "stale"):
                    growth.build(scene, out, "dry", sampler=scene, verify=True)
                self.assertEqual(art.read_bytes(), b"edited")


if __name__ == "__main__":
    unittest.main()
