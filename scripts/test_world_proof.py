"""Camera and input checks without a game process or GPU."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np
from PIL import Image

if __package__:
    from . import world_proof as proof
else:
    import world_proof as proof

ws = proof.ws


class ProofCameras(unittest.TestCase):
    def setUp(self):
        shape = (36, 58)
        self.terrain = ws.Terrain(42, np.full(shape, 280., dtype="f"), np.zeros(shape, "u2"),
                                  np.zeros(shape, "u2"), np.zeros(shape, "u2"), [])
        self.layers = np.zeros((len(ws.LAYERS), *shape, 4), dtype="u1")
        self.before = ws.encode(self.terrain, self.layers)

    def test_isolated_wet_cells_set_target_height_for_optics_only(self):
        self.layers[6, 8:16, 11:20] = 77
        self.terrain.water[12, 16] = 318
        stats, mask = proof.changes(self.before, ws.encode(self.terrain, self.layers), self.terrain)
        self.assertEqual(stats["cells"], 8*9)
        self.assertEqual(stats["focus"], 1)
        self.assertEqual(set(stats["fields"]), set(ws.LAYERS[6]))
        views = proof.cameras(self.terrain, mask)
        self.assertEqual(set(views), {"top", "slope", "reverse"})
        for pose in views.values():
            self.assertEqual(pose[3:6], (264,318,200))
            self.assertGreater(pose[1], 318)
        self.layers[2, 8:16, 11:20, 2] = 1
        stats, mask = proof.changes(self.before, ws.encode(self.terrain, self.layers), self.terrain)
        self.assertEqual(stats["focus"], 8*9)
        self.assertEqual(proof.cameras(self.terrain, mask)["top"][4], 280)

    def test_never_place_oblique_camera_outside_map(self):
        for row, col in ((0,0), (0,-1), (-1,0), (-1,-1)):
            mask = np.zeros_like(self.terrain.height, bool)
            mask[row,col] = True
            views = proof.cameras(self.terrain, mask)
            self.assertIn("top", views)
            for x, y, z, *_ in views.values():
                self.assertTrue(0 <= x < 58*16 and 0 <= z < 36*16 and y > 280)

    def test_noop_different_light_or_different_scene_not_a_paint_comparison(self):
        with self.assertRaisesRegex(ValueError, "identical"):
            proof.changes(self.before, self.before, self.terrain)
        self.layers[1, 0, 0, 3] = 1
        other = ws.encode(self.terrain, self.layers, suns=((.4,1.),(.2,2.)))
        with self.assertRaisesRegex(ValueError, "same map"):
            proof.changes(self.before, other, self.terrain)
        self.terrain.key += 1
        with self.assertRaisesRegex(ValueError, "same map"):
            proof.changes(self.before, ws.encode(self.terrain, self.layers), self.terrain)

    def test_count_pixels_once_and_avoid_unsigned_wraparound(self):
        with TemporaryDirectory() as tmp:
            a, b = Path(tmp)/"a.png", Path(tmp)/"b.png"
            Image.new("RGB", (4,1), (255,0,14)).save(a)
            im = Image.new("RGB", (4,1), (255,0,14))
            im.putpixel((0,0), (0,255,255))
            im.putpixel((1,0), (243,12,2))
            im.putpixel((2,0), (255,0,27))
            im.save(b)
            result = proof.difference(a,b)
            self.assertEqual((result["changed"],result["pixels"]), (2,4))
            self.assertAlmostEqual(result["mean_rgb_delta"], (255*2+241+36+13)/12, places=5)


if __name__ == "__main__":
    unittest.main()
