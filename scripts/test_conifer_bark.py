"""Geometry regressions for the shared Studio / runtime WKM3 recipes."""
from collections import Counter
import math
import unittest

if __package__:
    from .world_recipes import conifers, nature
else:
    from world_recipes import conifers, nature


class BarkTests(unittest.TestCase):
    def test_closed_bole_tapers_and_the_uv_seam_shares_grain(self):
        wood = nature.pine_trunk()
        self.assertEqual(len(wood), 96*3)
        edges = Counter()
        for start in range(0, len(wood), 3):
            face = wood[start:start+3]
            for a, b in zip(face, face[1:] + face[:1]):
                edges[a[:3], b[:3]] += 1
        self.assertTrue(all(edges[b, a] == count == 1 for (a, b), count in edges.items()))
        levels = sorted({v[1] for v in wood})
        collar, lower, high = ([v for v in wood if v[1] == y] for y in levels[1:4])
        radius = lambda ring: max(math.hypot(x, z) for x, _, z, *_ in ring)
        self.assertGreater(radius(collar), 1.22 * radius(lower))
        self.assertGreater(radius(lower), 1.20 * radius(high))
        self.assertGreater(len({v[8] for v in collar}), 5)
        for ring in (collar, lower, high):
            ends = [{v[:3] + v[7:] for v in ring if v[6] == u} for u in (0., 1.)]
            self.assertTrue(ends[0])
            self.assertEqual(*ends)

    def test_near_root_knees_cross_soil_and_stay_in_the_paired_mesh(self):
        trunk = nature.pine_trunk()
        signatures = set()
        for form, recipe in enumerate(conifers.habitat.library()[0]):
            for variant in (0, 1):
                growth = list(conifers._base_growth(recipe.seed, variant, form))
                wood = conifers.stems(form, variant)
                self.assertEqual(wood[:len(trunk)], trunk)
                tips = set()
                for (start, knee, tip), _, _, _ in growth:
                    if tip[1] < 0:
                        self.assertGreater(knee[1], 0.)
                        self.assertGreater(start[1], knee[1])
                        self.assertGreater(math.hypot(tip[0], tip[2]), .10)
                        tips.add(tip)
                self.assertEqual(len(tips), 5)
                signatures.add(frozenset(tips))
                limit = len(trunk) + 9*sum(g[-1] for g in growth)
                self.assertTrue(tips.issubset({v[:3] for v in wood[len(trunk):limit]}))
                # All the original parent and daughter shoots still fit,
                # with the exact former four-sided primary branch cost.
                arms = [a for a in conifers._arms(form, variant) if a[6] >= .14]
                daughters = sum(a[6] > .25 and a[3] != 3 and a[2] % 3 != 0 for a in arms)
                self.assertEqual(len(wood), len(trunk) + 36*len(arms) + 27*daughters)
        self.assertEqual(len(signatures), 6)

    def test_folded_needles_cover_chart_once_and_touch_wood_at_both_joints(self):
        for form, recipe in enumerate(conifers.habitat.library()[0]):
            arm = next(a for a in conifers._arms(form, 0) if a[3] != 3 and a[6] > .25)
            _, _, _, cell, y, angle, reach, drop, *_ = arm
            crown = []
            conifers._bough(crown, 0, recipe, arm)
            rib = crown[:8*3]
            for t in (.31, .70):
                self.assertIn(conifers._joint(y, reach, drop, angle, t), [v[:3] for v in rib])
            area = 0.
            for i in range(0, len(rib), 3):
                a, b, c = [v[6:8] for v in rib[i:i+3]]
                det = (b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0])
                self.assertGreater(det, 0.)
                area += det/2
            self.assertAlmostEqual(area, .484**2)
            self.assertEqual({int(2*v[6]) + 2*int(2*v[7]) for v in rib}, {cell})
            self.assertEqual(len(crown)//3, 6 + 2*(recipe.forks + min(recipe.forks, 3)))


if __name__ == "__main__":
    unittest.main()
