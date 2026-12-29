"""Match Land.apply's local min(size-origin, grid extent) at a partial edge."""
import unittest

import numpy as np

if __package__:
    from . import studio_land
else:
    import studio_land


class LandExtent(unittest.TestCase):
    def setUp(self):
        self.h = np.full((28, 32), 100, "i4")
        self.m = np.full(self.h.shape, 7, "u1")
        self.pool = dict(kind="pond", points=[[170, 130]], level=96, delta=7, radius=25)

    def test_width_depth_limit_points_without_moving_sample_centres(self):
        for extent, point in [((249, 224), [249, 100]), ((256, 218), [40, 218]),
                              ((248, 224), [40, 20]), ((256, 216), [40, 20])]:
            with self.assertRaises(ValueError):
                studio_land.apply(self.h, self.m, 8, [dict(self.pool, points=[point])], extent=extent)
        self.assertTrue((self.h == 100).all())

    def test_inner_water_is_identical_on_full_and_partial_fields(self):
        expected = studio_land.apply(self.h.copy(), self.m.copy(), 8, [self.pool])
        for extent in ((249, 219), (256, 224), (300, 310)):
            actual = studio_land.apply(self.h.copy(), self.m.copy(), 8, [self.pool], extent=extent)
            self.assertEqual(actual, expected)

    def test_one_dm_spill_at_the_real_edge_aborts_atomically(self):
        # The final sample spans [248,256). Force a narrow, wet connection
        # at x=250 by altering only the physical subcell relief in this test.
        basin = dict(self.pool, points=[[220, 126]], radius=25)
        def offset(x, z):
            return -9 if 230 <= x <= 250 and z == 126 else 0
        with self.assertRaisesRegex(ValueError, "world boundary"):
            studio_land.apply(self.h, self.m, 8, [basin], extent=(251, 219), offset=offset)
        self.assertTrue((self.h == 100).all())
        self.assertTrue((self.m == 7).all())
        self.assertTrue(studio_land.apply(self.h, self.m, 8, [basin], offset=offset))


if __name__ == "__main__":
    unittest.main()
