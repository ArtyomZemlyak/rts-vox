import unittest

import numpy as np

if __package__:
    from .terrain_runoff import contributing_area
else:
    from terrain_runoff import contributing_area


class RunoffTests(unittest.TestCase):
    def test_isolated_plane_and_local_sinks(self):
        for shape in [(1,1),(2,8),(3,2)]:
            p = np.full(shape,120.)
            np.testing.assert_array_equal(contributing_area(p),np.ones(shape))
        slope = np.array([[6,5,4,0,1,3,7]])
        np.testing.assert_array_equal(contributing_area(slope),[[1,2,3,7,3,2,1]])
        np.testing.assert_array_equal(contributing_area(slope.T,.5).T,
                                      [[1,1.5,1.75,2.75,1.75,1.5,1]])

    def test_split_in_a_corner_and_longer_diagonal(self):
        field = np.array([[6.,1.],[1.,1.]])
        inflow = contributing_area(field)-1.
        self.assertAlmostEqual(inflow.sum(),1.)
        self.assertAlmostEqual(inflow[0,1],inflow[1,0])
        self.assertAlmostEqual(inflow[1,1]/inflow[1,0],2.**-.75)
        step = contributing_area(field,.41)-1.
        self.assertAlmostEqual(step[0,1]/inflow[0,1],.41)
        self.assertAlmostEqual(step[1,1]/inflow[1,1],.41**np.sqrt(2.))

    def test_every_branch_reaches_a_low_point(self):
        from scipy.ndimage import minimum_filter
        height = np.random.default_rng(42).integers(0,63,(84,122))
        floor = height == minimum_filter(height,3,mode="nearest")
        reference = contributing_area(height)
        self.assertAlmostEqual(reference[floor].sum(),height.size)
        np.testing.assert_allclose(reference, contributing_area(height.T).T, rtol=2e-13)
        np.testing.assert_allclose(reference, contributing_area(height[::-1])[::-1],rtol=2e-13)
        damp = contributing_area(height,.85)
        self.assertTrue(np.all(damp <= reference+1.e-10))
        np.testing.assert_array_equal(contributing_area(height,0.),1.)
        for bad in ([], [1,2], [[np.nan]], [[np.inf]], [[]]):
            with self.assertRaises(ValueError):
                contributing_area(bad)
        for t in (1.001, -.05, np.nan):
            with self.assertRaises(ValueError):
                contributing_area(height,t)
