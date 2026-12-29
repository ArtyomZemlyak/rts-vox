import unittest
import numpy as np
from . import range_buttresses as faults


class TestButtress(unittest.TestCase):
    def setUp(self):
        z, x = np.indices((193, 205), dtype='f')
        self.x, self.z = (x-102)*80., (z-96)*80.

    def sculpt(self, h):
        return faults.weather(h, 80., 1800., 272.)

    def test_slope_preserves_a_planar_face(self):
        h = 5150.+.10*self.x+.26*self.z
        for field in [self.x*0.+340., h, .41*h]:
            self.assertLess(float(np.max(abs(self.sculpt(field)))), .01)

    def test_excludes_play_and_the_full_near_belt(self):
        h = 4980.+.4*self.x+250.*np.cos(self.z/211.)
        h0 = h.copy()
        q = self.sculpt(h)
        np.testing.assert_array_equal(h, h0)
        np.testing.assert_array_equal(q, self.sculpt(h))
        self.assertTrue(np.all(q[np.maximum(np.abs(self.z), np.abs(self.x))<3560.] == 0.))
        self.assertLess(q.min(), -20.)
        self.assertGreater(q.max(), 8.)
        self.assertTrue(np.all(h+q > 272.))

    def test_draw_and_spur_follow_the_direction_of_the_grade(self):
        # The same U-shaped gulley flows in orthogonal directions.
        # Its shoulders must not become deeper than the bed.
        for sign in (-1, 1):
            h = 4880.+.38*self.x+sign*192.*np.exp(-(self.z/235.)**2)
            q = self.sculpt(h)
            np.testing.assert_allclose(q.T, self.sculpt(h.T), atol=.003, rtol=.0005)
            self.assertGreater(float((sign*q[(self.x>5400.)&(self.x<6000.)&(self.z==0.)]).mean()), 6.)

    def test_invalid_grade_and_missing_samples(self):
        for pitch in (-1., 0., np.nan):
            with self.assertRaises(ValueError):
                faults.weather(self.x, pitch, 1800., 272.)
        with self.assertRaises(ValueError):
            self.sculpt(np.asarray([[0.]]))
        bad = self.x.copy()
        bad[89, 11] = np.inf
        with self.assertRaises(ValueError):
            self.sculpt(bad)

    def test_art_direction_does_not_add_closed_basins(self):
        from .range_highlands import spill_depth
        z,x = self.z,self.x
        zone = (np.maximum(abs(x),abs(z))-900.>2650.)
        h = np.rint(650.+.035*x+np.maximum(0., abs(z-5500.)-480.))
        # One original natural hollow, then a shoulder raised over a draw.
        h[139:170,93:102] -= 104
        trial = h.copy()
        trial[152:177,73:76] += 175
        trial[163:171,94:116] -= 93
        old = spill_depth(h, zone)
        bad = spill_depth(trial, zone)
        self.assertGreater((bad-old).max(),80.)
        change = faults.outlet_allowance(h, trial, 80., 1800.)
        self.assertTrue(np.all(change[~zone] == 0.))
        amended = spill_depth(np.rint(trial+change), zone)
        self.assertTrue(np.all(amended<=old))
        self.assertLess(float(change.min()), -10.)
        self.assertGreater(float(change.max()), 10.)
        self.assertFalse(faults.outlet_allowance(h, h, 80., 1800.).any())

    def test_outlet_cannot_cut_across_join(self):
        base = 530.+self.z*.1
        trial = base.copy()
        trial[94:101,93:130] = 770.
        self.assertFalse(faults.outlet_allowance(base,trial,80.,1800.).any())
        with self.assertRaises(ValueError):
            faults.outlet_allowance(trial[1:],base,80.,1800.)
