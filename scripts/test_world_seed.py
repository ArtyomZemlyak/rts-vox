"""Physical output, protected approaches, exact survey recipe and stale variants."""

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np

if __package__:
    from . import proving_ground as pg, world_terraces as land, world_seed as seeded, world_build
else:
    import proving_ground as pg
    import world_terraces as land
    import world_seed as seeded
    import world_build


class TestTerraces(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.parent = pg.MAP.read_bytes()
        cls.variant, cls.signals, cls.proof = seeded.derive(431, "granite")

    def test_occupancy_and_hydrology_are_preserved(self):
        before = land.from_map(self.parent)
        after = land.from_map(self.variant)
        keep = self.signals["weight"] == 0.0
        self.assertGreater(keep.mean(), 0.24)
        np.testing.assert_array_equal(after[keep], before[keep])
        # Both bases, both water bodies, the well and all approach roads.
        for x, z in [
            (1200, 1500),
            (8800, 8500),
            (3440, 4328),
            (pg.POND_X, pg.POND_Z),
            (4440, 4440),
            (5560, 3570),
            (2120, 1600),
            (5610, 4100),
        ]:
            self.assertTrue(keep[z // 16, x // 16])
        z, x = np.indices(keep.shape, dtype="f") * 16 + 8
        for width, points in pg.ROADS:
            for (a, b), (u, v) in zip(points, points[1:]):
                n = max(abs(u - a), abs(v - b)) // 16 + 2
                xx = np.linspace(a, u, n).astype(int) // 16
                zz = np.linspace(b, v, n).astype(int) // 16
                inner = int(width // 32) + 5
                for i, j in ((inner, 0), (0, inner), (-inner, 0), (0, -inner)):
                    np.testing.assert_array_equal(
                        keep[(zz + i).clip(0, len(z) - 1), (xx + j).clip(0, len(x) - 1)], True
                    )
        self.assertEqual(pg.kit.blocks(self.parent), pg.kit.blocks(self.variant))
        self.assertEqual(
            self.parent.partition(b"    relief:")[2], self.variant.partition(b"    relief:")[2]
        )
        self.assertGreater(self.proof["changed_samples"], 40000)
        self.assertLessEqual(int((after >> 4).max()), 925)
        self.assertGreater(self.proof["changed_habitat"], 64)
        old = land.FOREST.findall(self.parent)
        new = land.FOREST.findall(self.variant)
        self.assertEqual(len(new), len(pg.WOODS))
        for a, b in zip(old, new, strict=True):
            self.assertEqual(len(a), len(b))
            self.assertTrue(all(y == 48 for x, y in zip(a, b) if x == 48))

    def test_physical_variant_repeats_and_the_recipe_tracks_terrain(self):
        repeat, _, data = seeded.derive(431, "granite")
        self.assertEqual(self.proof, data)
        self.assertTrue(self.variant == repeat)
        x = land.from_map(self.variant)
        y = land.from_map(seeded.derive(459, "granite")[0])
        z = land.from_map(seeded.derive(431, "sandstone")[0])
        self.assertGreater(np.count_nonzero(x != y), 40000)
        self.assertGreater(np.count_nonzero(x != z), 10000)
        with TemporaryDirectory() as temp:
            scene = Path(temp) / "world.ron"
            scene.write_bytes(self.variant)
            item = world_build.select_recipe(scene, None, "auto", None)
            self.assertEqual(item["recipe"].__name__, "generated_fields")
            self.assertIn(seeded.habitat.LIBRARY, item["inputs"])
            scene.write_bytes(self.variant + b"// edited\n")
            with self.assertRaisesRegex(ValueError, "differs from"):
                world_build.select_recipe(scene, None, "auto", None)

    def test_bad_parameters_and_existing_output(self):
        for bad in (True, -1, 1 << 32):
            with self.assertRaises(ValueError):
                seeded.derive(bad, "granite")
        with self.assertRaises(ValueError):
            seeded.derive(431, "unknown")
        with (
            TemporaryDirectory() as temp,
            patch.object(seeded, "derive", return_value=(self.variant, self.signals, self.proof)),
        ):
            out = Path(temp)
            source = out / "world.ron"
            source.write_bytes(b"work in progress")
            with self.assertRaises(FileExistsError):
                seeded.build(out, 431, "granite")
            self.assertEqual(source.read_bytes(), b"work in progress")
            self.assertFalse((out / "seed.json").exists())


if __name__ == "__main__":
    unittest.main()
