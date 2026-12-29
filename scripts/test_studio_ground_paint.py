"""Small CPU tests of final-world paint, including actual world_build blending."""
import unittest

import numpy as np

if __package__:
    from . import studio_ground_paint as paint, world_build
else:
    import studio_ground_paint as paint
    import world_build


class GroundPaint(unittest.TestCase):
    def setUp(self):
        self.h = np.full((36, 40), 80, "i4")
        self.grass = np.zeros_like(self.h, "u1")
        self.p = dict(size=[320, 256, 288], origin=[0, 0], rows=36, cols=40, cell=8,
                      heights=self.h, relief=[], interpolated=True, roads=[])
        self.pine = [[118, 80, 118, 122, 94, 122, 5, "pine", 2],
                     [106, 94, 106, 134, 113, 134, 4, "pine", 2],
                     [110, 113, 110, 130, 128, 130, 4, "pine", 2]]

    def render(self, rows):
        return paint.layers(self.p, rows, self.grass, 16)

    def test_no_edit_and_no_silhouette_from_canopy_or_buried_ore(self):
        self.assertEqual(self.render([]), {})
        self.assertEqual(self.render([r[:8]+[-1] for r in self.pine]), {})
        self.assertEqual(self.render(self.pine[1:]), {})
        self.assertEqual(self.render([[8, 50, 8, 150, 75, 60, 17, None, 3]]), {})

    def test_litter_and_clearance_monotonically_blend_and_have_a_finite_edge(self):
        masks = self.render(self.pine)
        self.assertEqual(set(masks), {"grass", "forest_litter"})
        self.assertEqual(masks["grass"][7, 7].tolist(), [0, 255])
        self.assertGreater(masks["forest_litter"][7, 7, 1], masks["forest_litter"][7, 8, 1])
        self.assertGreater(masks["forest_litter"][7, 8, 1], 0)
        layer = np.full((14, 18, 20, 4), 137, "u1")
        world_build.apply_masks(layer, {k: (None, None, v[..., 0], v[..., 1]) for k, v in masks.items()})
        self.assertTrue((layer[:, 0] == 137).all())
        self.assertTrue((layer[2, ..., 0] <= 137).all())
        self.assertTrue((layer[4, ..., 0] >= 137).all())
        self.assertEqual(layer[2, 7, 7, 0], 0)
        self.assertGreater(layer[4, 7, 7, 0], 200)

    def test_two_vertical_contacts_and_air_cuts(self):
        wall = [64, 80, 64, 160, 120, 160, 3, "frame", 1]
        cut = [80, 80, 80, 144, 120, 144, 0, None, 1]
        pad = [64, 76, 64, 160, 80, 160, 2, "deck", 1]
        self.assertEqual(self.render([wall, cut])["grass"][7, 7, 1], 0)
        self.assertEqual(self.render([pad, wall, cut])["grass"][7, 7, 1], 255)
        self.assertEqual(self.render([wall, cut])["grass"][4, 4, 1], 255)

    def test_painted_density_wins_under_crown_except_real_contact_or_road(self):
        self.grass.fill(55)
        self.grass[3, 3] = 255
        self.p["roads"] = [dict(points=[[0, 88], [319, 88]], width=12)]
        mask = self.render(self.pine)["grass"]
        self.assertEqual(mask[7, 8].tolist(), [140, 255])
        self.assertEqual(mask[7, 7].tolist(), [0, 255])
        self.assertEqual(mask[1, 1].tolist(), [0, 255])
        self.assertFalse(mask[5].any())

    def test_water_is_clipped_to_the_actual_bed_even_with_old_style_index(self):
        self.p["originalCount"] = 1
        self.h[:, 16:] = 90
        seed = [64, 74, 64, 192, 84, 160, 11, None, -1]
        old = [16, 74, 16, 48, 84, 48, 11, None, -1]
        mask = self.render([old, seed])["grass"]
        self.assertEqual(mask[1, 1, 1], 0)
        self.assertEqual(mask[6, 5, 1], 255)
        self.assertEqual(mask[6, 10, 1], 0)

    def test_signed_relief_and_shifted_origin_change_contact(self):
        self.p.update(origin=[11, 7], size=[336, 256, 304])
        rock = [118, 82, 118, 122, 97, 122, 6, "crag_bed_q1", 1]
        self.assertEqual(self.render([rock]), {})
        values = np.zeros((9, 9), "i1")
        values[2:7, 2:7] = 2
        self.p["relief"] = [dict(cell=1, size=[9, 9], origin=[116, 116], offsets=values.tobytes().hex())]
        self.assertEqual(self.render([rock])["grass"][7, 7, 1], 255)


if __name__ == "__main__":
    unittest.main()
