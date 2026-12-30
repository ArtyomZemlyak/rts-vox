"""Focused checks for the close conifer sprays at the shared instance scale."""
from math import dist, hypot
from unittest import TestCase, main

if __package__:
    from .audit_needle_light import corners
    from .world_recipes import conifers
else:
    from audit_needle_light import corners
    from world_recipes import conifers


class ConiferNeedleTests(TestCase):
    def test_shaping_preserves_the_axis_at_each_joint(self):
        for form, tree in enumerate(conifers.habitat.library()[0]):
            for variant in (0, 1):
                for arm in conifers._arms(form, variant):
                    for point, _, _, _, spans in conifers._shoots(tree, arm, 0):
                        for t in (*spans, .88):
                            left, right = point(-1., t), point(1., t)
                            centre = tuple((a+b)*.5 for a, b in zip(left, right))
                            self.assertLess(dist(centre, point(0., t)), 1.e-12)

    def test_close_sprays_keep_width_on_tall_instances(self):
        # After the emitter fits the complete crown to its bounds, inspect
        # the U edge on both faces of each daughter quad. Instance scale
        # is (0.42, 1, 0.42) for this tall-tree regression fixture.
        total = mixed = 0
        for form, tree in enumerate(conifers.habitat.library()[0]):
            for variant in (0, 1):
                rows = conifers.pine(0, form, variant)
                i = 0
                for arm in conifers._arms(form, variant):
                    i += (6 if arm[3] == 3 else 8) * 3
                    for *_, spans in conifers._shoots(tree, arm, 0):
                        for _ in range(2 * (len(spans) - 1)):
                            tri = rows[i:i+3]
                            i += 3
                            [(a, b)] = [(a, b) for a, b in zip(tri, tri[1:] + tri[:1])
                                        if a[7] == b[7]]
                            self.assertAlmostEqual(abs(a[6]-b[6]), .484)
                            dx, dy, dz = (a[k]-b[k] for k in range(3))
                            length = hypot(.42*dx, dy, .42*dz)
                            self.assertGreater(length, 0.)
                            self.assertLess(abs(dy)/length, .93)
                            mixed += len({hand for _, hand, _ in corners(tri)}) > 1
                            total += 1
                self.assertEqual(len(rows)-i, 18)  # three leader quads
        self.assertGreater(total, 3000)
        self.assertLess(mixed/total, .02)


if __name__ == "__main__":
    main()
