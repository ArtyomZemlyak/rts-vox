"""Small CPU acceptance and --vectors stream for studio_world/ridge.test.cjs."""
import json
import sys
import unittest

import numpy as np

if __package__:
    from . import studio_land as land, studio_map
else:
    import studio_land as land
    import studio_map


def ridge(points, r=176, height=150, erosion=70, mat=6):
    return dict(kind="ridge", points=points, radius=r, delta=height, strength=erosion,
                level=85, material=mat)


def flat(rows=41, cols=109):
    return np.full((rows, cols), 80, np.int32), np.full((rows, cols), 7, np.uint8)


class Ridge(unittest.TestCase):
    def test_reversal_retrace_and_disjoint_ground(self):
        points = [[56, 104], [704, 439], [813, 318], [1271, 310], [1402, 0]]
        reference = flat()
        land.apply(*reference, 16, [ridge(points)])
        for path in [points[::-1], points + points[::-1], points[:2] + points[1:]]:
            other = flat()
            land.apply(*other, 16, [ridge(path)])
            for a, b in zip(other, reference):
                np.testing.assert_array_equal(a, b)
        self.assertTrue((reference[0][:, 100:] == 80).all())
        self.assertTrue((reference[1][:, 100:] == 7).all())

    def test_profiles_are_physical_distinct_and_respect_the_same_mask(self):
        default = dict(ridge([[184,400],[1752,400]], r=320, height=220),edge="soft")
        p = dict(source="c"*64, size=[2016,512,864], cell=16, maxLevel=510)
        mask = np.zeros((54,126),bool)
        mask[18:33,81:83] = True
        shapes = []
        for props in ({},{"profile":"alpine"},{"profile":"mesa"}):
            cmd = dict(default,**props)
            history = studio_map.wrap(p,[cmd])
            self.assertEqual(studio_map.validate(history,p),[cmd])
            h,m = flat(*mask.shape)
            land.apply(h,m,16,[cmd],protected=mask)
            self.assertTrue((h[mask]==80).all() and (m[mask]==7).all())
            self.assertTrue((h>=80).all() and (h<=300).all())
            self.assertTrue((m[h==80]==7).all())
            h2,m2 = flat(*mask.shape)
            land.apply(h2,m2,16,[dict(cmd,points=cmd["points"][::-1])],protected=mask)
            np.testing.assert_array_equal(h,h2)
            np.testing.assert_array_equal(m,m2)
            shapes.append(h)
        legacy,alpine,mesa = shapes
        self.assertGreater(np.count_nonzero(abs(legacy-alpine)>30),400)
        self.assertGreater(np.count_nonzero(mesa>200),1.45*np.count_nonzero(alpine>200))
        self.assertGreater(np.max(abs(np.diff(mesa,axis=0))),60)
        for extra in (dict(profile=None),dict(profile="cone"),dict(profile="mesa",kind="raise")):
            invalid = dict(default,**extra)
            with self.assertRaises(ValueError):
                studio_map.validate(studio_map.wrap(p,[invalid]),p)
            h,m = flat(*mask.shape)
            with self.assertRaises(ValueError):
                land.apply(h,m,16,[default,invalid],protected=mask)
            self.assertTrue((h==80).all() and (m==7).all())

    def test_no_uniform_tube_and_real_erosion(self):
        # Horizontal trace through sample centres, many broad changes along strike.
        def sculpt(power):
            h, m = flat()
            land.apply(h, m, 16, [ridge([[184, 328], [1560, 328]], erosion=power)])
            return h-80, m

        shape, material = sculpt(80)
        initial, _ = sculpt(1)
        self.assertTrue(0 <= shape.min() <= shape.max() <= 150)
        self.assertGreater(np.ptp(shape[20, 12:97]), 14)
        self.assertGreater(np.mean(shape[14:19, 12:97]), np.mean(shape[22:27, 12:97]))
        self.assertLess(shape.sum(), initial.sum())
        self.assertGreater((shape < initial).sum(), 100)
        self.assertTrue((material[shape == 0] == 7).all())
        self.assertTrue((material[shape >= 30] == 6).any())
        self.assertTrue((material[(shape > 0) & (shape < 30)] == 7).all())
        self.assertTrue((shape[:10] == 0).all() and (shape[31:] == 0).all())

    def test_detail_is_retained_and_room_is_checked_before_lifting(self):
        h, m = flat(9, 9)
        cmd = ridge([[72, 72]], r=88, height=96)
        del cmd["material"]
        land.apply(h, m, 16, [cmd], ceiling=97, offset=lambda x, z: 5 if x == 72 else -3)
        self.assertEqual(int(h[4, 4]), 91)
        self.assertLessEqual(h.max(), 96)
        self.assertEqual(int(m[4, 4]), 7)  # Under 20% of designed rise.
        h, m = flat(9, 9)
        land.apply(h, m, 16, [cmd])
        self.assertIn(6, m)

    def test_protection_overlap_and_atomic_rejection(self):
        cmd = ridge([[72, 72]], r=84, height=64, mat=10)
        h, m = flat(9, 9)
        mask = np.eye(9, dtype=bool)
        with self.assertRaises(ValueError):
            land.apply(h, m, 16, [cmd, dict(cmd, material=11)], protected=mask)
        self.assertTrue((h == 80).all() and (m == 7).all())
        land.apply(h, m, 16, [cmd], protected=mask)
        first = h.copy()
        land.apply(h, m, 16, [cmd], protected=mask)
        np.testing.assert_array_equal(h-80, 2*(first-80))
        self.assertTrue((h[mask] == 80).all() and (m[mask] == 7).all())
        self.assertTrue((h[~mask] > 80).any())

    def test_soft_height_edit_preserves_anchors_and_legacy_history(self):
        h, m = flat(17, 29)
        mask = np.zeros_like(h, bool)
        mask[7:10, 10:13] = True
        old = dict(ridge([[184, 136]], r=320, erosion=100), kind="flatten", level=310)
        eased = dict(old, level=138, edge="soft")
        land.apply(h, m, 16, [eased, eased], protected=mask)
        self.assertTrue((h[mask] == 80).all())
        self.assertTrue(80 < h[8, 13] <= 89)
        self.assertTrue((np.diff(h[8, 12:21]) > 0).all())
        self.assertEqual(h[8, 20], 138)
        self.assertGreater(h[6, 13], h[7, 13])
        for levels, value in (([old], 310), ([old, dict(old, edge="soft")], 310),
                              ([old, dict(eased, level=300)], 300)):
            copy, mat = flat(*h.shape)
            land.apply(copy, mat, 16, levels, protected=mask)
            self.assertEqual(copy[8, 13], value)
        unchanged = h.copy()
        for bad in (dict(old, edge=False), dict(old, edge="hard"), dict(eased, kind="paint")):
            with self.assertRaises(ValueError):
                land.apply(h, m, 16, [old, bad], protected=mask)
            np.testing.assert_array_equal(h, unchanged)

    def test_small_cells_and_large_relief_have_no_eight_cell_cliff(self):
        # 20 m uplift on a 20 cm grid used to create a 15.7 m vertical
        # change between samples seven and eight at an anchor.
        cmd = dict(ridge([[1, 1]], r=450, erosion=100), kind="flatten", level=280, edge="soft")
        for shape in [(1, 219), (219, 1)]:
            h, m = flat(*shape)
            mask = np.zeros_like(h, bool)
            mask[0, 0] = True
            land.apply(h, m, 2, [cmd], protected=mask)
            diff = np.diff(h.ravel())
            self.assertTrue(((diff >= 0) & (diff <= 2)).all())
            self.assertEqual(h.flat[0], 80)
            self.assertEqual(h.flat[-1], 280)

    def test_clearance_finds_the_closest_anchor_even_across_rows(self):
        for shape in [(9, 40), (22, 13)]:
            mask = np.zeros(shape, bool)
            mask[1, 2] = mask[6, 0] = mask[-1, -3] = True
            j, i = np.indices(shape)
            costs = []
            for a, b in zip(*np.nonzero(mask)):
                x, z = abs(b-i), abs(a-j)
                costs.append(np.maximum(x, z)*256+np.minimum(x, z)*106)
            for cell in (2, 17, 64):
                expected = np.maximum(0, np.minimum.reduce(costs)-128)*cell
                np.testing.assert_array_equal(land._setback(mask, cell), expected)


def vectors(profile=None):
    # Every case has a shifted origin, mixed base materials, protected cells,
    # a real signed residual tile and a clipped final row/column. Coordinates
    # enter the JS API in world space and the Python brush in grid space.
    for cell, rows, cols, path, erosion, r, mat in (
        (16, 38, 57, [[0, 1], [294, 372], [587, 348], [890, 230]], 86, 198, 6),
        (8, 34, 39, [[120, 150]], 31, 97, 10),
        (5, 19, 32, [[15, 18], [97, 61], [31, 76], [2, 43]], 100, 48, 0),
        (4, 39, 26, [[71, 3], [10, 125], [71, 3]], 1, 21, 8),
        (2, 32, 48, [[72, 2], [3, 55], [70, 50]], 61, 25, 7),
        (32, 13, 25, [[8, 50], [262, 189], [772, 389]], 75, 132, 6),
        (16, 1, 21, [[0, 0], [332, 4]], 91, 22, 6),
    ):
        ox, oz = 11, 15
        width, depth = cols*cell-1, rows*cell-1
        h, m = flat(rows, cols)
        i, j = np.indices(h.shape)
        h += (3*i+7*j) % 23
        m[(i+3*j) % 7 == 1] = 0
        mask = (i*7+j) % 19 == 0
        tile = np.zeros((13, 15), np.int8)
        tile[1:-1, 1:-1] = np.arange(143).reshape(11, 13) % 17-8
        patch = dict(origin=[ox, oz], size=[15, 13], cell=4, offsets=tile.tobytes().hex())
        p = dict(cell=cell, cols=cols, rows=rows, size=[ox+width, 189, oz+depth], origin=[ox, oz],
                 relief=[patch], waterBudget=0, blockBudget=0)
        fn = studio_map.residual(p)
        initial = [v.ravel().tolist() for v in (h, m, mask)]
        commands = [
            ridge(path, r=r, height=126, erosion=erosion, mat=mat),
            ridge(path[::-1], r=max(2, r//2), height=22, erosion=40),
            dict(ridge([path[0]], r=2*cell), kind="smooth"),
        ]
        if cell in (5, 8, 32) or rows == 1:
            commands[0]["edge"] = commands[2]["edge"] = "soft"
            commands += [dict(commands[0], kind=kind, level=104, delta=12)
                         for kind in ("raise", "lower", "flatten")]
        if profile:
            commands[0]["profile"] = profile
        land.apply(h, m, cell, commands, protected=mask, offset=fn, ceiling=189,
                   extent=(width, depth))
        visible = h + np.array([[fn(x*cell+cell//2, z*cell+cell//2)
                                 for x in range(cols)] for z in range(rows)])
        world = [dict(cmd, points=[[x+ox, z+oz] for x, z in cmd["points"]]) for cmd in commands]
        yield dict(project=p, initial=initial, commands=world,
                   expected=[v.ravel().tolist() for v in (h, m, visible)])


if __name__ == "__main__":
    if sys.argv[1:] == ["--vectors"]:
        for profile in (None, "alpine", "mesa"):
            for row in vectors(profile):
                print(json.dumps(row, separators=(",", ":")))
    else:
        unittest.main()
