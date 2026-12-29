"""Regression checks for physical ford depth versus water-box billing."""
import unittest

if __package__:
    from . import studio_river as river
    from .test_studio_bank import setup
else:
    import studio_river as river
    from test_studio_bank import setup


class FordLayers(unittest.TestCase):
    def test_box_union_is_bed_relative_on_both_axes(self):
        p, h, *_ = setup()
        for mode in ("ford", "ford_x"):
            route = [(mode, (50, 50, 57, 57))]

            def layer(lo, hi, left=50, right=57):
                x, z, u, w = left, 52, right, 55
                if mode == "ford_x":
                    x, z, u, w = z, x, w, u
                return [x, lo, z, u, hi, w, 11]

            low, high = layer(80, 81), layer(81, 82)
            with self.subTest(mode=mode):
                with self.assertRaisesRegex(ValueError, "Discontinuous"):
                    river._clearance(p, h, [high, high], route)
                self.assertEqual(river._clearance(p, h, [low, low], route), [(1, 1)])
                self.assertEqual(river._bill([low, low]), 2 * river._bill([low]))
                for boxes in ([low, high], [high, low], [layer(77, 82), high, low]):
                    self.assertEqual(river._clearance(p, h, boxes, route), [(2, 2)])
                overlap = [layer(79, 81, 50, 55), layer(80, 82, 53, 57)]
                self.assertEqual(river._clearance(p, h, overlap, route), [(1, 2)])
                with self.assertRaisesRegex(ValueError, "1..2 dm"):
                    river._clearance(p, h, [low, layer(82, 83)], route)


if __name__ == "__main__":
    unittest.main()
