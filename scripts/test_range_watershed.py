"""Small, analytical terrain cases. No game window, world or external DEM."""
import unittest
import numpy as np

if __package__:
    from . import range_survey as survey
else:
    import range_survey as survey


class DrainageTests(unittest.TestCase):
    def test_no_incision_on_flat_plateau_or_open_planar_slope(self):
        z, x = np.indices((160,160), dtype="f")
        for h in (np.full_like(x, 500.), 330.+2.*x+7.*z):
            change = survey.drainage_sculpt(h, 80., 1800., 272.)
            self.assertTrue(np.all(np.isfinite(change)))
            self.assertEqual(change.dtype, np.float32)
            self.assertLess(float(np.max(abs(change[30:-30,30:-30]))), .01)

    def test_connected_gully_and_unchanged_playable_square(self):
        z, x = np.indices((160,160), dtype="f")
        h = 530.+7.*z+30.*abs(x-80.)
        original = h.copy()
        delta = survey.drainage_sculpt(h, 80., 1800., 272.)
        np.testing.assert_array_equal(original,h)
        self.assertTrue((delta[68:92,68:92] == 0).all())
        self.assertLess(float(delta[15:53,80].mean()), -15.)
        self.assertGreater(float(delta[15:53,64].mean()), -2.)
        self.assertLessEqual(float(delta.max()), 22.)
        self.assertTrue((delta >= -.34*(h-272.)-.001).all())
        np.testing.assert_array_equal(delta, survey.drainage_sculpt(h, 80., 1800., 272.))

    def test_rejects_bad_spacing_and_nonfinite_data(self):
        h = np.zeros((8,8), dtype='f')
        for bad in (0., -3., np.nan, np.inf):
            with self.assertRaises(ValueError):
                survey.drainage_sculpt(h, bad, 80., 0.)
        h[1, 1] = np.nan
        with self.assertRaises(ValueError):
            survey.drainage_sculpt(h, 80., 80., 0.)


class HabitatTests(unittest.TestCase):
    def test_sunlit_clumps_respect_water_roads_canopy_and_yards(self):
        z, x = np.indices((107, 131), dtype="f")
        h = np.full_like(x, survey.pg.GROUND + 97.)
        blank = np.zeros_like(h)
        verge = np.where(x < 12, 0., 95.)
        shore = np.asarray(x < 18, dtype="f")
        wash, litter = np.asarray(z < 13, dtype="f"), np.asarray(z > 87, dtype="f")
        service = np.zeros((*x.shape, 4), dtype="f")
        service[:, 26:30, 0] = 1.
        service[:, 35:39, 3] = 1.
        wet = x > 119
        locked = (x < 18) | (z < 13) | (z > 87) | wet | (service.max(axis=-1) > 0)
        zone = survey.grassland(h, verge, shore, wash, litter, service, wet)
        fields = tuple(blank + n for n in (.48, .13, .26, .55))
        after = survey.steppe_fields(zone, *fields)
        for a,b in zip(fields,after):
            np.testing.assert_array_equal(a[locked], b[locked])
            self.assertTrue(((b >= 0.) & (b <= 1.)).all())
        self.assertGreater(float(np.std(after[0][~locked])), .09)
        self.assertGreater(float(np.corrcoef(after[0][~locked], after[2][~locked])[0,1]), .35)
        second = survey.grassland(h, verge, shore, wash, litter, service, wet)
        for a,b in zip(zone,second):
            np.testing.assert_array_equal(a,b)

    def test_vegetation_queries_match_when_subdivided(self):
        z, x = np.indices((85, 140), dtype="f")
        x, z = (x + .5)*16., (z + .5)*16.
        fields = survey.yard.service_fields(x,z,10000)
        full = survey.yard.ecology(x,z,10000,fields)
        cropped = np.s_[1:54, 25:117]
        part = survey.yard.ecology(x[cropped],z[cropped],10000,fields[cropped])
        for a,b in zip(full,part):
            np.testing.assert_array_equal(a[cropped], b)


class EscarpmentTests(unittest.TestCase):
    def test_southern_edge_is_fixed_and_breaks_follow_both_resolutions(self):
        z, x = np.indices((82, 166), dtype="f")
        x, z = (x+313.)*16., -z*16.
        height = np.full_like(x, 444.)
        def sample(x, z, h):
            return survey.rock.breakwalls(x, z, 10000., h, -z)
        original = height.copy()
        after = sample(x, z, height)
        self.assertTrue(np.isfinite(after).all())
        np.testing.assert_array_equal(original, height)
        np.testing.assert_array_equal(after[0], height[0])
        coarse = np.s_[::5, ::5]
        part = np.s_[3:78, 71:137]
        for q in (coarse, part):
            np.testing.assert_allclose(sample(x[q], z[q], height[q]), after[q], rtol=2.e-6, atol=.002)
        self.assertGreater(float(np.ptp(after[6:40, 82])), 12.)

    def test_wash_incises_both_branches_and_spares_low_ground(self):
        # At z = -720 the trunk and tributary run through the two
        # low points, leaving a peninsula of intact rock between them.
        x = np.array([6686., 6800., 6907.], dtype="f")
        z = np.full_like(x, -720.)
        zero = np.zeros_like(x)
        def carve(h):
            return survey.rock.weather_rim(x, z, -z, np.full_like(x, h), *([zero]*5))
        np.testing.assert_array_equal(carve(48.), np.full_like(x, 48.))
        left, middle, right = carve(470.)
        self.assertLess(float(left), float(middle)-30.)
        self.assertLess(float(right), float(middle)-45.)

    def test_far_masses_preserve_wash_and_leave_the_near_ring_untouched(self):
        z, x = np.indices((144, 151), dtype="f")
        x, z = 13100.+x*80., 12600.+z*80.
        h = np.full_like(x, 1600.)
        lock = np.full_like(h, 3550.)
        np.testing.assert_array_equal(survey.rock.divide(x,z,h,lock), h)
        distance = np.hypot(x-10000., z-10000.)
        new = survey.rock.divide(x,z,h,distance)
        self.assertGreater(float(new.min()), 0.)
        self.assertLess(float(new.min()), 780.)
        self.assertGreater(float(new.max()), 1980.)
        part = np.s_[2::3, 10::5]
        np.testing.assert_allclose(new[part], survey.rock.divide(
            x[part],z[part],h[part],distance[part]), rtol=2.e-6, atol=.002)
