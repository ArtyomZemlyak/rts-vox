import unittest

import numpy as np

from aaa_uv import dilate, island_ids, mip_bleed, raster


class UVTests(unittest.TestCase):
    def test_shared_diagonal_half_open_and_overlap(self):
        quad = [[[0,0],[1,0],[1,1]], [[0,0],[1,1],[0,1]]]
        counts, hits = raster(quad, 32)
        self.assertTrue((counts == 1).all())
        self.assertEqual(hits.sum(), 1024)
        counts, _ = raster(quad*2, 32)
        self.assertTrue((counts == 2).all())
        self.assertEqual(raster(quad, 32, conflicts=True).tolist(), [])
        self.assertEqual(raster(quad + [quad[0]], 32, conflicts=True).tolist(), [0, 2])

    def test_fold_inside_a_wide_span_includes_both_faces(self):
        triangles = [[[0,0],[1,0],[0,1]], [[.22,.14],[.28,.14],[.26,.2]],
                     [[.8,.8],[.9,.8],[.8,.9]]]
        self.assertEqual(raster(triangles, 128, conflicts=True).tolist(), [0, 1])

    def test_no_texel_and_invalid_uv(self):
        _, hits = raster([[[0,0],[.001,0],[0,.001]]], 16)
        self.assertEqual(hits[0], 0)
        for val in [-.1, 1.1, np.nan]:
            with self.assertRaises(ValueError):
                raster([[[0,0],[val,0],[0,1]]], 16)

    def test_voronoi_seeds_include_true_black_and_respect_strip(self):
        ids = np.zeros((64,64), int)
        ids[10,12], ids[10,22], ids[1,22] = 1, 2, 3
        base = np.zeros((64,64,3), np.uint8)
        base[10,22], base[1,22] = [255,0,0], [0,255,255]
        normal = np.full_like(base, 192)
        padded = dilate(ids, {"albedo":base, "normal":normal}, 9, strip=4)
        self.assertEqual(padded[10,16], 1)
        self.assertFalse(base[10,16].any())
        self.assertEqual(padded[10,18], 2)
        self.assertEqual(base[10,18,0], 255)
        self.assertFalse(base[4:,:,1].any())
        self.assertEqual(padded[60,22], 0)
        self.assertAlmostEqual(np.linalg.norm(normal[10,18]/127.5-1), 1., places=2)

    def test_padding_reduces_mip_black_without_moving_uv(self):
        base = np.zeros((64,64,3), np.uint8)
        base[6:10,6:10] = base[20:27,20:27] = 110
        ids = island_ids(base[:,:,0] > 0)
        before = mip_bleed(ids,base)
        dilate(ids, {"albedo":base}, 32)
        after = mip_bleed(ids,base)
        self.assertEqual(before[5]["mixed"], 1.)
        self.assertEqual(before[4]["mixed"], 0.)
        self.assertLess(after[5]["black"], before[5]["black"]/2)


if __name__ == "__main__":
    unittest.main()
