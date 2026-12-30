"""Small tests of the measured tree recipes, with no renderer or catalogue rebuild."""
from math import dist, hypot
from unittest import TestCase

from scripts.audit_tree_sprays import check_clusters
from scripts.world_recipes import conifers, range_industrial


class TreeFanTests(TestCase):
    def test_daughter_ribs_and_chart_seams(self):
        for form, recipe in enumerate(conifers.habitat.library()[0]):
            for variant in (0, 1):
                for arm in conifers._arms(form, variant):
                    if arm[3] == 3:
                        continue
                    fans = list(conifers._shoots(recipe, arm, 0))
                    self.assertEqual(len(fans), recipe.forks)
                    # The first child is physically joined to the same elbow
                    # as the main folded surface and retains its LOD1 heading.
                    point, direction, *_ = fans[0]
                    y, angle, reach, drop = arm[4:8]
                    expected = conifers._joint(y, reach, drop, angle, .31)
                    self.assertLess(dist(expected, point(0., 0.)), 1e-10)
                    self.assertEqual(direction, next(conifers._shoots(recipe, arm, 1))[1])
                    crown = []
                    conifers._bough(crown, 0, recipe, arm)
                    start = 24
                    for _, _, cell, _, cuts in fans:
                        stop = start + 6 * (len(cuts)-1)
                        chart = {}
                        for x, y, z, nx, ny, nz, u, v, tint in crown[start:stop]:
                            self.assertEqual(cell, int(2*u)+2*int(2*v))
                            self.assertAlmostEqual(hypot(nx, ny, nz), 1.)
                            vertex = (x, y, z, nx, ny, nz, tint)
                            self.assertEqual(vertex, chart.setdefault((u, v), vertex))
                        self.assertEqual(len(chart), 2*len(cuts))
                        start = stop
                    self.assertEqual(start, len(crown))

    def test_young_chart_is_warmest_at_the_tip(self):
        # Tints are sRGB bytes. Check that vigorous new growth has a gradient
        # without applying the same full brightness to its petiole.
        recipe = conifers.habitat.library()[0][0]
        arm = next(a for a in conifers._arms(0, 0) if a[3] != 3 and (a[0]+a[1]) % 7 == 0)
        _, _, cell, tint, _ = next(conifers._shoots(recipe, arm, 0))
        self.assertEqual(cell, 2)
        other = (*arm[:3], 1, *arm[4:])
        fir = next(conifers._shoots(recipe, other, 0))[3]
        self.assertLess((fir >> 8) & 255, (tint >> 8) & 255)
        crown = []
        conifers._bough(crown, 0, recipe, arm)
        growth = crown[24:36]
        for v in growth:
            green = (v[8] >> 8) & 255
            if v[7] < .51:
                self.assertAlmostEqual(green, .60 * ((tint >> 8) & 255), delta=.51)
            if v[7] > .98:
                self.assertGreater(green, (tint >> 8) & 255)

    def test_broadleaf_necks_and_midlines(self):
        for seed, weeping in ((594, False), (714, True)):
            _, leaves = range_industrial.deciduous(seed, weeping)
            self.assertEqual(len(leaves), 35*38*3)
            check_clusters(leaves)
            ratios = []
            for i in range(0, len(leaves), 114):
                for j in range(9):
                    fan = leaves[i+60+j*6:i+66+j*6]
                    base = dist(fan[0][:3], fan[1][:3])
                    width = dist(fan[2][:3], fan[4][:3])
                    ratios.append(base/width)
                    self.assertEqual(fan[2], fan[3])
                    self.assertEqual(fan[0], fan[5])
            self.assertTrue(.59 < sum(ratios)/len(ratios) < .67)
