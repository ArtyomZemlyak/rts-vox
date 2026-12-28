import unittest
import numpy as np

if __package__:
    from . import aaa_bc, rail_bed
else:
    import aaa_bc
    import rail_bed


class TrackSurface(unittest.TestCase):
    def test_static_pack_is_a_strict_subset_of_the_vehicle_profile(self):
        names = ("albedo", "normal", "orm")
        maps = {k: np.full((8, 8, 3), [129, 131, 252], dtype="u1") for k in names}
        outputs = aaa_bc.encode_surface(maps, side=8)
        self.assertEqual(set(outputs), set(names))
        for k, data in outputs.items():
            self.assertEqual(aaa_bc.read_ktx(k, data, side=8).shape, (8, 8, 3))
        with self.assertRaises(ValueError):
            aaa_bc.encode_surface(maps, side=9)
        with self.assertRaises(ValueError):
            aaa_bc.encode(maps)

    def test_aggregate_is_tileable_with_bounded_micro_relief(self):
        m = rail_bed.materials(rail_bed.ROOT / "aggregate.png")
        self.assertLess(float(m["orm"][:, :, 2].max()), 1)
        self.assertGreaterEqual(int(m["normal"][:, :, 2].min()), 235)
        self.assertGreater(float(m["normal"][:, :, :2].std()), 1.)
        for axis in [0, 1]:
            color = np.moveaxis(m["albedo"].astype("f"), axis, 0)
            edge = np.abs(color[-1] - color[0]).mean()
            inside = np.abs(np.diff(color, axis=0)).mean()
            self.assertLess(float(edge), 1.35 * float(inside))

    def test_baked_tiles_match_the_source(self):
        rail_bed.bake(verify=True)


if __name__ == "__main__":
    unittest.main()
