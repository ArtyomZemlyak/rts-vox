"""Fast CPU checks for shared map operations, independent of scene assets."""
import unittest

import numpy as np

if __package__:
    from . import studio_land as land
    from .asset_studio_terrain import height_at
else:
    import studio_land as land
    from asset_studio_terrain import height_at


def grid(shape=(38, 43), h=102):
    return np.full(shape, h, np.int32), np.full(shape, 7, np.uint8)


def pool(x=156, z=156, **changes):
    return dict(dict(kind="pond", points=[[x, z]], radius=25, delta=6, level=98), **changes)


def volume(boxes):
    return sum((u-x)*(v-y)*(w-z) for x, y, z, u, v, w, _ in boxes)


class Land(unittest.TestCase):
    def test_window_matches_engine_reference_at_centres_seams_and_frame(self):
        for cell in (2, 3, 16, 31, 64):
            h = np.array([[31, 60, 24], [17, 95, 48], [11, 30, 27]], np.int32)
            n = cell*3
            w = land.ground_window(h, cell, 0, 0, n, n)
            flat = h.ravel().tolist()
            for z in (0, cell//2, cell, n-2, n-1):
                for x in range(n):
                    self.assertEqual(w[z, x], height_at(flat, 3, cell, x, z))
            cut = land.ground_window(h, cell, 1, 2, n, n-1, offset=lambda x, z: x%3-z%2)
            zz, xx = np.ogrid[2:n-1, 1:n]
            np.testing.assert_array_equal(cut, w[2:-1, 1:]+xx%3-zz%2)
        h, _ = grid((2, 7))
        h[0, 6] = 12
        self.assertEqual(land.ground_window(h, 7, 46, 1, 49, 4)[0, 2], 12)

    def test_round_stroke_acts_once_and_skips_protected_samples(self):
        h, m = grid((8, 11), 100)
        a, b = [10, 10], [30, 10]
        cmd = dict(kind="raise", points=[a, b, a], radius=8, delta=8, strength=50)
        lock = np.zeros(h.shape, bool)
        lock[2, 5] = True
        self.assertEqual(land.apply(h, m, 4, [cmd], protected=lock), [])
        self.assertEqual(h[2, 5], 100)
        self.assertEqual(h[2, 4], 104)
        self.assertEqual(h[3, 4], 103)
        self.assertEqual(h[4, 4], 101)
        self.assertEqual(h[5, 4], 100)
        land.apply(h, m, 4, [dict(cmd, kind="lower"), dict(cmd, kind="paint", material=10)],
                   protected=lock)
        self.assertTrue((h == 100).all())
        self.assertEqual(m[2, 5], 7)
        self.assertTrue((m[4, 2:8] == 10).all())
        self.assertTrue((m[5] == 7).all())

    def test_smooth_is_snapshot_based_and_flatten_uses_absolute_level(self):
        h, m = grid((3, 7), 60)
        h[1, 1] = 90
        land.apply(h, m, 5, [dict(kind="smooth", points=[[7, 7]], radius=5, strength=50)])
        self.assertEqual(h[1, 1], 78)
        self.assertEqual(h[1, 0], 63)  # floor((60+floor((90+180)/4))/2)
        self.assertEqual(h[1, 2], 63)
        flatten = dict(kind="flatten", points=[[7, 7]], radius=1, level=101)
        land.apply(h, m, 5, [flatten], offset=lambda x, z: 3)
        self.assertEqual(h[1, 1], 98)
        cap = dict(kind="raise", points=[[7, 7]], radius=1, delta=100)
        land.apply(h, m, 5, [cap], ceiling=110)
        self.assertEqual(h[1, 1], 109)
        land.apply(h, m, 5, [dict(cap, kind="lower", delta=4095)])
        self.assertEqual(h[1, 1], 1)

    def check_fill(self, h, cell, boxes, level, offset=None):
        rows, cols = h.shape
        ground = land.ground_window(h, cell, 0, 0, cols*cell, rows*cell,
                                    offset=offset).astype(np.int32)
        actual = np.zeros_like(ground)
        for i, (x, y, z, u, v, w, material) in enumerate(boxes):
            self.assertEqual(material, 11)
            self.assertTrue(0 < x < u < cols*cell and 0 < z < w < rows*cell and 0 < y < v <= level)
            for a, b, c, d, e, f, _ in boxes[:i]:
                self.assertFalse(x < d and a < u and y < e and b < v and z < f and c < w)
            area = np.s_[z:w, x:u]
            actual[area] += np.maximum(0, v-np.maximum(ground[area], y))
        # Every submerged voxel must be seeded. The unedited plain is dry.
        expected = np.maximum(0, level-ground)
        self.assertTrue(expected.any())
        np.testing.assert_array_equal(actual, expected)
        self.assertFalse(land.water_spills(ground, actual > 0, level))
        return expected

    def test_pond_relief_and_exact_budget(self):
        def extra(x, z):
            return 2
        h, m = grid()
        boxes = land.apply(h, m, 8, [pool()], offset=extra)
        depth = self.check_fill(h, 8, boxes, 98, extra)
        self.assertEqual(depth[156, 156], 6)
        self.assertEqual(m[19, 19], 10)
        self.assertGreater(len(set((depth > 0).sum(axis=1))), 8)
        a, b = grid()
        self.assertEqual(land.apply(a, b, 8, [pool()], offset=extra,
                                    water_budget=volume(boxes), block_budget=len(boxes)), boxes)
        np.testing.assert_array_equal(a, h)
        np.testing.assert_array_equal(b, m)

    def test_bent_river_crosses_tiles_and_accepts_engine_capacity(self):
        river = dict(kind="river", points=[[220, 480], [420, 420], [640, 530], [900, 445]],
                     radius=50, delta=8, level=98, material=8)
        h, m = grid((56, 80))
        boxes = land.apply(h, m, 16, [river], water_budget=600000, block_budget=128)
        self.assertLessEqual(len(boxes), 128)
        self.assertLessEqual(volume(boxes), 600000)
        depth = self.check_fill(h, 16, boxes, 98)
        self.assertGreater(int(depth.sum()), 262144)
        self.assertTrue(all(depth[z, x] > 0 for x, z in river["points"]))
        self.assertEqual(m[530//16, 640//16], 8)
        self.assertEqual(depth[420, 640], 0)

    def test_two_disjoint_ponds_and_cropped_input(self):
        h, m = grid((52, 111))
        a, b = h[:, 3:-5], m[:, 3:-5]
        boxes = land.apply(a, b, 5, [pool(80, 100), pool(406, 120)])
        self.check_fill(a, 5, boxes, 98)
        self.assertTrue((h[:, :3] == 102).all())
        self.assertTrue((m[:, -5:] == 7).all())

    def test_rejects_bad_strokes_and_rolls_back_entire_batch(self):
        paint = dict(kind="paint", points=[[12, 12]], radius=8, material=6)
        lock = np.zeros(grid()[0].shape, bool)
        lock[19, 19] = True
        for commands, kwargs in (
                ([pool()], dict(protected=lock)), ([pool()], dict(block_budget=0)),
                ([pool()], dict(water_budget=1)), ([pool(3, 12)], {}),
                ([pool(), pool(165, 160)], {}), ([pool(level=4)], {}),
                ([pool(kind="river")], {}), ([pool(material=11)], {}),
                ([pool(radius=7)], {}), ([dict(paint, strength=0)], {}),
                ([dict(paint, material=True)], {}), ([dict(paint, points=[[344, 0]])], {}),
                ([dict(paint, points=[[1.3, 88]])], {}), ([dict(paint, unknown=1)], {}),
                ([dict(paint, kind="raise")], {}), ([pool()], dict(protected=lock.astype(int)))):
            h, m = grid()
            with self.subTest(commands=commands, options=list(kwargs)):
                with self.assertRaises(ValueError):
                    land.apply(h, m, 8, [paint, *commands], **kwargs)
                self.assertTrue((h == 102).all() and (m == 7).all())

    def test_checks_voxel_rim_and_final_terrain_after_all_commands(self):
        # Neither feature crosses a sample centre. They are visible only
        # after exact interpolation and residual sampling at voxel pitch.
        for offset, message in ((lambda x, z: -22 if z == 157 else 0, "spill"),
                                (lambda x, z: 22 if x == 157 else 0, "disconnected")):
            h, m = grid()
            with self.assertRaisesRegex(ValueError, message):
                land.apply(h, m, 8, [pool()], offset=offset)
            self.assertTrue((h == 102).all())
        h, m = grid()
        breach = dict(kind="lower", points=[[156, 156], [270, 156]], radius=10, delta=18)
        with self.assertRaisesRegex(ValueError, "spill"):
            land.apply(h, m, 8, [pool(), breach])
        self.assertTrue((h == 102).all() and (m == 7).all())


if __name__ == "__main__":
    unittest.main()
