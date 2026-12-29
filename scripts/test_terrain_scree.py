import unittest

import numpy as np

from scripts import terrain_scree as scree


class ScreeTest(unittest.TestCase):
    def test_graph_never_crosses_boundary_or_flows_uphill(self):
        z, x = np.indices((41, 52))
        h = (x*7 + z*11) % 17
        graph, slope = scree.falls(h, 16.)
        end, start = graph.nonzero()
        self.assertTrue(np.all(h.ravel()[start] > h.ravel()[end]))
        iz, ix = np.unravel_index(start, h.shape)
        jz, jx = np.unravel_index(end, h.shape)
        self.assertLessEqual(np.max(abs(iz-jz)+abs(ix-jx)), 2)
        self.assertLessEqual(np.max(abs(iz-jz)), 1)
        self.assertLessEqual(np.max(abs(ix-jx)), 1)
        np.testing.assert_allclose(np.asarray(graph.sum(axis=0)).ravel(),
                                   (slope.ravel()>0.).astype('f'), atol=3e-7)

    def test_grade_break_sorts_grains_and_preserves_every_class(self):
        dz, dx = np.indices((23, 57))
        h = np.maximum(0., 33.-dx)*5 + np.maximum(0., 9.-dx)*17
        mass = np.zeros_like(h)
        mass[11,2] = 100
        out = scree.settle(h, 16., mass)
        np.testing.assert_allclose(out.sum(axis=(0,1)), [56.,44.], atol=1e-4)
        centres = (out*dx[...,None]).sum(axis=(0,1))/[56.,44.]
        self.assertGreater(centres[1], centres[0]+8.)
        self.assertFalse(out[:,34:].any())
        self.assertFalse(out[:,:2].any())
        rotated = scree.settle(np.rot90(h+710),16.,np.rot90(mass))
        np.testing.assert_allclose(rotated,np.rot90(out),atol=5.e-6)
        np.testing.assert_allclose(scree.settle(h,16.,mass,1).sum(axis=(0,1)),
                                   [56.,44.],atol=1e-5)

    def test_flat_sink_no_wrap_and_no_random_debris(self):
        field = np.zeros((23,28,47,4),dtype='u1')
        field[1,:,:,0] = 255
        self.assertFalse(scree.materials(field,16).any())
        h = np.zeros((19,21),dtype='f')
        source = h.copy()
        source[3,3] = 1.
        np.testing.assert_allclose(scree.settle(h,16,source),
                                   source[...,None]*np.array([.56,.44]))

    def test_protect_tracks_shore_and_apron_and_keep_input(self):
        field = np.zeros((23,41,57,4),dtype='u1')
        h = np.clip(np.arange(57)*18-100,0,243)
        field[0,:,:,2] = h
        field[1,:,:,0] = 255
        field[1,8,:,0] = 100
        field[3,12,:,2] = 255
        field[5,16,:,2] = 255
        field[12,19,:,3] = 255
        original = field.copy()
        p = scree.materials(field,16)
        np.testing.assert_array_equal(field,original)
        self.assertTrue(np.all((p>=0.) & (p<=1.)))
        self.assertGreater(p[...,0].max(), .51)
        self.assertGreater(p[...,2].max(), .19)
        self.assertFalse(p[[8,12,16,19]].any())
        self.assertTrue((p[...,0]>=p[...,1]).all())
        np.testing.assert_array_equal(scree.materials(field,16),p)

    def test_reject_invalid_surface(self):
        h = np.ones((3,4),dtype='f')
        for height, pitch in [(h,0.), (h,-1.),(h*np.nan,16.), (np.ones(8),16.)]:
            with self.assertRaises(ValueError):
                scree.falls(height,pitch)
        with self.assertRaises(ValueError):
            scree.materials(np.zeros((22,3,3,4),dtype='u1'),16)
        with self.assertRaises(ValueError):
            scree.settle(h,16,-h)
