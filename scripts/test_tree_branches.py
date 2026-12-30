"""CPU checks of the same branch geometry exported to WKM3 and Studio."""
from collections import Counter
from math import dist, hypot
from unittest import TestCase

from scripts.audit_tree_sprays import VERTEX
from scripts.world_recipes import branches, conifers, range_industrial
from scripts.world_recipes.geometry import sub


def packed(rows):
    return [VERTEX.unpack(VERTEX.pack(*v)) for v in rows]


def boundary(rows):
    edges = Counter()
    for i in range(0, len(rows), 3):
        tri = rows[i:i+3]
        for a, b in zip(tri, tri[1:] + tri[:1]):
            edges[a[:3], b[:3]] += 1
    return [a for a, b in edges if not edges[b, a]]


def middle(a, b, fraction=.5):
    return tuple(p*(1.-fraction) + q*fraction for p, q in zip(a[:3], b[:3]))


class BranchTests(TestCase):
    def test_bark_tube_points_out_and_only_root_is_open(self):
        path = [(0.,0.,0.), (.06,.03,.02), (.10,.04,.045), (.15,.046,.10)]
        for sides in (3, 4, 5):
            rows = []
            branches.sweep(rows, path, [.012,.009,.004,0.], sides,
                           0xAE9382, .315, .46, 5.6, .22)
            self.assertEqual(len(rows), 3*5*sides)
            self.assertEqual(len(boundary(rows)), sides)
            self.assertEqual(sum(v[:3] == path[-1] for v in rows), sides)
            for a in rows:
                self.assertAlmostEqual(hypot(*a[3:6]), 1.)
                if a[6] == 0.:
                    self.assertIn((*a[:6], .22, *a[7:]), rows)
            self.check_orientation(packed(rows))

    def check_orientation(self, rows):
        for i in range(0, len(rows), 3):
            a, b, c = rows[i:i+3]
            normal = branches.cross(sub(b,a), sub(c,a))
            self.assertGreater(hypot(*normal), 0.)
            self.assertGreater(sum(sum(x*y for x, y in zip(normal, v[3:6]))
                                   for v in (a, b, c)), 0.)

    def test_broadleaf_stem_has_only_buried_lower_boundary(self):
        for seed, weeping, cost in ((594, False, 3754), (714, True, 3686)):
            bark, crowns = map(packed, range_industrial.deciduous(seed, weeping))
            self.assertEqual(len(bark), cost*3)
            rim = boundary(bark[:284*3])
            self.assertEqual(len(rim), 12)
            self.assertLess(max(p[1] for p in rim), 0.)
            points = {p[:3] for p in bark}
            # Every leaf cluster, including the last leader, has a real tip.
            for i in range(0, len(crowns), 114):
                base = middle(crowns[i], crowns[i+1])
                self.assertLess(min(dist(base, p) for p in points), 1.e-6)
            self.check_orientation(bark)

    def test_sprays_and_their_twigs_seat_after_the_asymmetric_fit(self):
        for form, recipe in enumerate(conifers.habitat.library()[0]):
            for variant in (0, 1):
                leaves = packed(conifers.pine(0, form, variant))
                wood = packed(conifers.stems(form, variant))
                growth = list(conifers._base_growth(recipe.seed, variant, form))
                arms = list(conifers._arms(form, variant))
                costs = conifers._allocation(arms, growth)
                budget = sum(sides for _, _, _, sides in growth)
                self.assertEqual(sum(costs.values()) + budget, len(costs)*4)
                self.assertIn(5, costs.values())
                pos = len(conifers.nature.pine_trunk()) + budget*9
                self.check_orientation(wood[pos:])
                i = 0
                for arm in arms:
                    key, cell = arm[2:4]
                    pos += 9*costs.get(key, 0)
                    if cell == 3:
                        i += 18
                        continue
                    base = middle(leaves[i], leaves[i+1])
                    self.assertLess(hypot(base[0], base[2]), 1.e-6)
                    elbow, tip = leaves[i+2], leaves[i+11]
                    outer = middle(leaves[i+12], leaves[i+13])
                    if key in costs:
                        self.assertEqual(wood[pos-1][:3], tip[:3])
                    if arm[6] > .25 and key % 3:
                        pos += 27
                        m = middle(leaves[i+26], leaves[i+28])
                        end = middle(leaves[i+32], leaves[i+34])
                        target = middle(m, end, (.88-.54)/(1.-.54))
                        self.assertLess(dist(wood[pos-1][:3], target), 1.e-6)
                    i += 24
                    for j, (*_, cuts) in enumerate(conifers._shoots(recipe, arm, 0)):
                        t = conifers._anchor(key, j)
                        if t <= .31:
                            p = middle(base, elbow, t/.31)
                        elif t <= .70:
                            p = middle(elbow, tip, (t-.31)/.39)
                        else:
                            p = middle(tip, outer, (t-.70)/.30)
                        self.assertLess(dist(middle(leaves[i], leaves[i+1]), p), 1.e-6)
                        self.assertEqual(leaves[i], leaves[i+5])
                        i += 6*(len(cuts)-1)
                self.assertEqual(pos, len(wood))
                self.assertEqual(i+18, len(leaves))
