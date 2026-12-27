"""Small, analytical terrain cases. No game window, world or external DEM."""
import unittest
import numpy as np

if __package__:
    from . import range_survey as survey
else:
    import range_survey as survey


class DrainageTests(unittest.TestCase):
    def test_outlet_prefers_a_low_saddle_and_respects_the_mask(self):
        headland = survey.pg.headland
        # Both routes reach an open edge. Going round the high rib is
        # cheaper than digging through even a single tall column.
        h = np.full((14,17), 38)
        h[1:-1,-2] = 15
        h[5:9,3:9] = 20
        h[6,9:-2] = 21
        h[6,11] = 72
        h[5,10:13] = 24
        spill = h + survey.highlands.spill_depth(h, np.ones_like(h, bool))
        allowed = np.ones_like(h, bool)
        allowed[[0,-1]] = False
        allowed[:,[0,-1]] = False
        # A lower basin behind a closed rim is not an outlet.
        self.assertEqual(headland.outlet(h, spill, (7,5), 22, allowed, 4), [])
        h[6,-1] = 15
        spill = h + survey.highlands.spill_depth(h, np.ones_like(h, bool))
        path = headland.outlet(h, spill, (7,5), 22, allowed, 4)
        self.assertIn((5,11), path)
        self.assertNotIn((6,11), path)
        self.assertEqual(path[-1], (7,5))
        self.assertEqual(h[path[0]], 15)
        allowed[:,11] = False
        self.assertEqual(headland.outlet(h, spill, (7,5), 22, allowed, 4), [])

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
    def test_road_cut_filters_steep_raised_banks_only(self):
        z,x = np.mgrid[-8:9.,-8:9.]
        grade = survey.pg.GROUND + 210. + 1.62*survey.pg.CELL*x
        verge = np.full_like(x, 35.)
        wet = z == -2
        bank = (z == 2).astype(float)
        cut = survey.road_cut(grade, verge, wet, bank)
        self.assertGreater(cut[8,8],.99)
        self.assertTrue(np.all((0 <= cut) & (cut <= 1.)))
        self.assertFalse(cut[wet | (bank > .5)].any())
        for d in (-30.,0.,120.,160.):
            self.assertFalse(survey.road_cut(grade, 0*x+d, wet, bank).any())
        for h in (grade*0.+500., grade-500., 380.+.22*survey.pg.CELL*x):
            self.assertFalse(survey.road_cut(h, verge, wet, bank).any())

    def test_big_headlands_remain_keyed_to_their_faults_and_overlap_between_grids(self):
        rock = survey.rock
        known = dict((item[:2], item[2:]) for item in rock.WEST + rock.EAST)
        self.assertTrue(rock.BREACHES.keys() <= known.keys())
        for key, slots in rock.BREACHES.items():
            _, span, width, cap, dip = known[key]
            x = np.arange(-span, span, 8, dtype="f")
            field = np.zeros_like(x)
            face = field+width
            def heights(pos, band, breaks):
                return rock.recessed_beds(pos, band, span, width, cap, dip, breaks,
                                          (np.zeros_like(pos),)*5)
            unbroken = heights(x,face,())
            after = heights(x,face,slots)
            self.assertTrue(np.isfinite(after).all())
            self.assertTrue((after <= unbroken+.01).all())
            self.assertGreater(float((unbroken-after).max()), .06*cap)
            for q in (np.s_[::10], np.s_[4:45]):
                np.testing.assert_allclose(heights(x[q],face[q],slots), after[q], atol=.002)
            # Slots do not remove the protected centre of the ceiling.
            trail = x[np.abs(x) < .15*span]
            centre = np.zeros_like(trail)
            np.testing.assert_allclose(heights(trail,centre,slots), heights(trail,centre,()), atol=.002)

    def test_sheltered_soil_collects_on_a_ledge_and_stops_before_the_lip(self):
        z,x = np.indices((96,112),dtype='f')
        hill = np.full_like(x, survey.pg.GROUND+500.)
        hill[:,:9] -= 315.
        hill[42:46] += 52.
        full = np.ones_like(x)
        dry = np.zeros_like(full)
        hold = full.copy()
        hold[-12:] = 0.
        zone = (hold,full,full)
        shelf = survey.shelf_soil(hill,zone,dry,full)
        turf,stone,wet,_ = survey.apply_shelf_soil(shelf,dry,full,dry,dry)
        self.assertTrue((turf[13:24,32:56]>.7).all())
        self.assertTrue((stone[13:24,32:56]<.2).all())
        self.assertTrue((wet[13:24,32:56]>.36).all())
        for region in [np.s_[:,8:10], np.s_[42:46,:], np.s_[-12:,:]]:
            np.testing.assert_equal(turf[region],0.)
            np.testing.assert_equal(stone[region],1.)
        low = survey.shelf_soil(np.full_like(x,survey.pg.GROUND+70),zone,dry,full)
        np.testing.assert_equal(low[0],0.)
        # Low stone after cutting the plateau used to inherit the old
        # summit's bare bedrock even in a depositional spring hollow.
        terrace = np.full_like(x, survey.pg.GROUND+119)
        held = survey.shelf_soil(terrace,zone,dry,full)
        turf,stone,wet,_ = survey.apply_shelf_soil(held,dry,full,dry,dry)
        self.assertGreater(float(turf[40,50]),.54)
        self.assertLess(float(stone[40,50]),.35)
        self.assertGreater(float(wet[40,50]),.30)
        np.testing.assert_array_equal(turf[-12:],0.)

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

    def test_southern_cliff_uses_one_section_on_both_grids_before_the_wash(self):
        z,x = np.indices((158,267),dtype='f')
        x,z = 4390.+x*16.,54.-z*16.
        h = np.full_like(x,220.)
        j,i = np.indices((625,625),dtype='f')
        # A pitched escarpment rising through the two survey windows.
        base = 332.+107.*np.tanh(.216*(j-i*.32-179.))
        seams = np.full_like(j,25.)
        pattern = np.linspace(-1.,1.,80,dtype='f')[:,None].repeat(80,1)
        wall = (pattern,pattern)
        def sample(q):
            return survey.south_bench(x[q],z[q],h[q],base,seams,wall)
        full = sample(np.s_[:,:])
        np.testing.assert_array_equal(h,220.)
        np.testing.assert_array_equal(full[(z>=-74.)|(z<=-2210.)|(x<=4490.)|(x>=8420.)],220.)
        self.assertGreater(float(np.ptp(full)),130.)
        for q in (np.s_[::5,::5],np.s_[7::11,23:],
                  np.s_[19:32,90:125],np.s_[:10,0]):
            np.testing.assert_allclose(sample(q),full[q],atol=.002,rtol=2.e-6)
        # A replacement spur must not close the fork. Apply a constant
        # outcrop to isolate the order of the two operations.
        xx = np.arange(6510.,7080.,5.,dtype='f')
        zz = np.full_like(xx,-720.)
        sculpt = survey.rock.breakwalls(xx,zz,10000.,np.full_like(xx,120.),-zz,
                    headland=lambda a,b,c: np.full_like(c,411.))
        reference = survey.rock.weather_rim(xx,zz,-zz,np.full_like(xx,411.),
                                              *survey.rock.weather(xx,zz))
        np.testing.assert_allclose(sculpt,reference,atol=.002)
        self.assertGreater(float(np.ptp(sculpt)),44.)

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
