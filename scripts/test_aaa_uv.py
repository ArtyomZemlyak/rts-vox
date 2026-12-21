import unittest

import numpy as np

from aaa_uv import buried_faces, dilate, island_ids, mip_bleed, raster
from aaa_audit import tangent_response
from aaa_measure import emission_leaks


class UVTests(unittest.TestCase):
    def test_data_box_preserves_means_and_bounds_normal_moments(self):
        from aaa_surface import down_box
        steps = np.tile([0., 0., 0., 1., 1., 1.], (6, 1))
        np.testing.assert_array_equal(down_box(steps, 3), np.tile([0., .5, 1.], (3, 1)))
        x = down_box(2*steps-1, 3)
        lengths = np.hypot(x, down_box(np.zeros_like(steps), 3))
        np.testing.assert_array_equal(lengths[0], [1., 0., 1.])
        self.assertGreater((.4**4 + .35*(1-lengths[0,1]))**.25, .4)
        with self.assertRaises(ValueError):
            down_box(steps[:, :-1], 3)
        # A constant panel must not acquire a UV-border or fastener stamp.
        panel = np.ones((128,128), dtype=np.float32)
        np.testing.assert_array_equal(down_box(panel,64), panel[::2,::2])

    def test_emission_guards_cover_repeat_and_mip5(self):
        image = np.zeros((256,256,3),np.uint8)
        image[:32,:32,0] = 255
        inside = np.array([[[.02,.21],[.10,.21],[.02,.93]]])
        self.assertEqual(emission_leaks(inside,image,256),[0.]*6)
        for y in (.16,.98):
            outside = np.array([[[.02,y],[.10,y],[.02,y+.01]]])
            self.assertGreater(emission_leaks(outside,image,256)[5],0)

    def test_only_closed_convex_containment_culls_bake(self):
        xyz = np.array([[0,0,0],[1,0,0],[0,1,0],[0,0,1],
                        [.1,.1,.1],[.3,.1,.1],[.1,.3,.1],[.8,.8,.8]],float)
        faces = np.array([[0,2,1],[0,1,3],[0,3,2],[1,2,3],[4,5,6],[4,5,7]])
        parts = np.array([1,1,1,1,2,2])
        self.assertEqual(np.flatnonzero(buried_faces(xyz,faces,parts)).tolist(),[4])
        self.assertFalse(buried_faces(xyz,faces[1:],parts[1:]).any())

    def test_mirrored_positive_u_v_and_inverted_green(self):
        xyz = np.array([[0.,0,0],[1,0,0],[0,1,0],[0,0,0],[-1,0,0],[0,1,0]])
        uv = np.tile([[.3,.7],[.7,.7],[.3,.3]],(2,1))
        normal = np.tile([0.,0,1],(6,1))
        tangent = np.repeat([[1.,0,0,1],[-1.,0,0,-1]],3,axis=0)
        f = np.array([[0,1,2],[3,5,4]])
        result = tangent_response(xyz,normal,uv,tangent,f)
        for row in result.values():
            self.assertEqual(row,dict(samples=1,wrong_sign=0,inverted_u=0,inverted_v=0))
        tangent[3:,3] = 1
        bad = tangent_response(xyz,normal,uv,tangent,f)["1"]
        self.assertEqual([bad["wrong_sign"],bad["inverted_v"]],[1,1])

    def test_texel_owners_reject_unrelated_overlaps(self):
        f = [[[0,0],[1,0],[1,1]], [[0,0],[1,1],[0,1]]]
        self.assertEqual(set(np.unique(raster(f,32,owners=True))),{1,2})
        with self.assertRaises(ValueError):
            raster(f*2,32,owners=True)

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
