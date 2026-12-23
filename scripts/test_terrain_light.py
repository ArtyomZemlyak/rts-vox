"""Analytic and physical checks for the offline terrain light transport."""
import math
import unittest

import numpy as np
from scipy.sparse import csr_matrix

if __package__:
    from . import terrain_light as tl, world_survey as ws
else:
    import terrain_light as tl
    import world_survey as ws


class TerrainLightTests(unittest.TestCase):
    def test_projected_solid_angles_match_numerical_integration(self):
        for a,b,start,stop in ((0.,1.,0.,1.), (.6,.8,-.75,3.), (-.6,.8,.75,1.3),
                               (.71,.51,-1.,.04), (0.,1.,2.,17.)):
            theta = np.linspace(math.atan(start),math.atan(stop),8193)
            f = 2.*(a*np.cos(theta)+b*np.sin(theta))*np.cos(theta)
            ref = ((f[1:]+f[:-1])*.5*np.diff(theta)).sum()
            self.assertAlmostEqual(tl.projected_angle(a,b,stop)-
                                   tl.projected_angle(a,b,start),ref,places=7)

    def test_open_planes_expose_sky_with_no_reflected_energy(self):
        z,x = np.indices((19,34))
        for h in (0*x+155.,x*7.+z*3.+30.,x*4.-z*2.+120.):
            m,sky,n,b = tl.form_factors(h,16)
            self.assertEqual(m.nnz,0)
            np.testing.assert_array_equal(sky,np.ones_like(h))
            np.testing.assert_allclose(b,np.stack(n),atol=.002)
            out = tl.transfer(h,x*0,x<0,16,ws.SUNS,(sky,sky))
            self.assertEqual(out.shape,(3,*h.shape,4))
            self.assertFalse(out[...,:3].any())
            self.assertTrue((out[0,...,3]==1.).all())

    def test_surrounded_by_cone_with_unit_slope_has_half_open_sky(self):
        z,x = np.indices((41,41))
        h = np.hypot(x-20,z-20)*16
        m,sky,_,b = tl.form_factors(h,16,bias=0.)
        np.testing.assert_allclose(m.sum(axis=1).A1+sky.ravel(),1.,atol=2e-6)
        # A sampled cone is bilinear. On the (2,1) rays the first
        # half-cell sample is higher than a continuous cone at that point.
        half_cell = (1.+math.sqrt(2.))/math.sqrt(5.)
        self.assertAlmostEqual(sky[20,20],.25+.5/(1.+half_cell**2),places=5)
        # When every ray reaches the true tangent on an integer sample,
        # the sky fraction is exactly cos(45 degrees) squared.
        h = np.where(h<=16*7.5,0.,h)
        _,flat_sky,_,_ = tl.form_factors(h,16,bias=0.,reach=12)
        self.assertAlmostEqual(flat_sky[20,20],.5,places=5)
        np.testing.assert_allclose(b[:,20,20],[0.,1.,0.],atol=1e-5)
        self.assertTrue((m.data>=0.).all())

    def test_occluded_ground_never_contributes_and_open_direction_turns_away(self):
        h = np.zeros((29,41),dtype="f")
        h[:,16:18] = 60.
        m,sky,_,b = tl.form_factors(h,16)
        p = 14*h.shape[1]+13
        send = m.getrow(p).indices%h.shape[1]
        self.assertGreater(len(send),0)
        self.assertTrue((send==16).all())
        self.assertLess(b[0,14,13],-.1)
        self.assertGreater(b[0,14,20],.1)
        self.assertLess(sky[14,13],sky[14,4])
        # At the lip the tilted normal still sees the plain below.
        self.assertLess(sky[14,16],1.)
        h[:,18] = 60.
        _,flat_top,_,_ = tl.form_factors(h,16)
        self.assertEqual(flat_top[14,17],1.)

    def test_diffuse_transport_uses_sender_and_converges(self):
        matrix = csr_matrix([[0.,.5],[.25,0.]])
        rho = np.array([[[.5,.4,.3],[.2,.3,.4]]])
        source = np.array([[[0.],[1.]]])
        single = tl.propagate(matrix,rho,source,1)
        twice = tl.propagate(matrix,rho,source,2)
        np.testing.assert_allclose(single[0,0,0],[.1,.15,.2])
        np.testing.assert_array_equal(single[0,1,0],[0.,0.,0.])
        np.testing.assert_allclose(twice[0,1,0],.25*single[0,0,0]*rho[0,0])
        np.testing.assert_array_equal(twice[0,0,0],single[0,0,0])
        with self.assertRaises(ValueError):
            tl.propagate(matrix,rho*3,source,1)

    def test_shadow_masks_gate_sun_only_and_wet_ground_returns_less(self):
        z,x = np.indices((20,32))
        h = np.clip(x-14,0,6)*14.
        a = np.ones_like(h)
        sun = ((.44,-math.pi/2),(.44,math.pi/2))
        lit = tl.transfer(h,x*0,x<0,16,sun,(a,a))
        blocked = tl.transfer(h,x*0,x<0,16,sun,(a*0,a))
        wet = tl.transfer(h,x*0,x>=0,16,sun,(a,a))
        self.assertGreater(lit[1,10,12,0],lit[2,10,12,0])
        self.assertGreater(lit[1,10,12,0],wet[1,10,12,0])
        np.testing.assert_array_equal(lit[[0,2]],blocked[[0,2]])
        self.assertFalse(blocked[1,...,:3].any())
        self.assertTrue(((lit>=0)&(lit<=1)).all())

    def test_bad_input_never_bakes(self):
        for h,p in ((np.zeros((1,2)),16),(np.zeros((4,5)),0),(np.full((8,8),np.nan),16)):
            with self.assertRaises(ValueError):
                tl.form_factors(h,p)
        with self.assertRaises(ValueError):
            ws.encode(ws.Terrain(0,np.zeros((8,8)),None,None,None,[]),np.zeros((8,8,8,4),"u1"))


if __name__ == "__main__":
    unittest.main()
