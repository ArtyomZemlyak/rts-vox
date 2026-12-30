"""Small synthetic CPU cases, without a DEM, game, sampler or survey bake."""
import unittest
import numpy as np

if __package__:
    from . import range_orogeny as rg, terrain_horizon as hz
else:
    import range_orogeny as rg, terrain_horizon as hz


class Divide(unittest.TestCase):
    def test_an_unchanged_central_belt_and_distinct_spurs(self):
        z,x = np.indices((241,241),dtype="f")
        terrain = 272.+5700.*np.exp(-(((x-112)/25)**2+((z-198)/20)**2))
        before = terrain.copy()
        delta = rg.uplift(terrain,80.,2000.,272.)
        np.testing.assert_array_equal(before,terrain)
        np.testing.assert_array_equal(delta,rg.uplift(terrain,80.,2000.,272.))
        reach = np.maximum(abs(x-120),abs(z-120))*80.-1000.
        self.assertTrue((delta[reach<=2700.] == 0.).all())
        self.assertTrue((delta[reach>=7700.] == 0.).all())
        self.assertTrue((delta[terrain<=802.] == 0.).all())
        self.assertGreater(delta[198,112],950.)
        self.assertLess(delta.min(),-120.)
        self.assertGreater(delta[198,112]-np.mean(delta[193:204,107:118]),250.)
        self.assertTrue((terrain+delta >= 272.).all())
        self.assertTrue((delta>=-.27*(terrain-272.)-1.e-3).all())
        self.assertTrue((delta<= .31*(terrain-272.)+1.e-3).all())
        # Trace a ring across the connected shoulders. A cone, a single
        # ridge or uniform sharpening cannot create these separate arms.
        arms = np.zeros_like(terrain)
        rg._divide(terrain-272.,arms,80.,np.ones_like(terrain))
        a = np.arange(160)*(2.*np.pi/160)
        off = np.rint(np.stack((np.cos(a),np.sin(a)))*15).astype(int)
        high = arms[198+off[0],112+off[1]]>80.
        self.assertGreaterEqual(np.count_nonzero(high & ~np.roll(high,1)),4)

    def test_high_saddle_is_joined_but_deep_valley_stays_open(self):
        z,x = np.indices((141,161),dtype="f")
        left = np.exp(-(((x-56)/11.)**2+((z-70)/9.)**2))
        right = np.exp(-(((x-104)/13.)**2+((z-70)/11.)**2))
        high = 4000.+1560.*left+1850.*right
        low = high-3300.*np.exp(-((x-80.)/7.)**2)
        def section(h):
            delta = np.zeros_like(h)
            rg._divide(h,delta,80.,np.ones_like(h))
            return (h+delta)[70,56:105]
        ridge = section(high)
        # The saddle is visible between unequal tops. It joins them on
        # a continuous inclined crest, retaining no tall intermediate tooth.
        self.assertGreater(ridge[-1]-ridge[0],350.)
        self.assertGreater(ridge.min(),high[70,80]+530.)
        self.assertLess(ridge.min(),ridge[0]-770.)
        self.assertTrue((np.diff(ridge[:24]) < 0.).all())
        self.assertTrue((np.diff(ridge[25:]) > 0.).all())
        # A pitched lip leads into the pass. The satellite is no longer
        # a uniformly triangular miniature of the main summit.
        self.assertLess(ridge[0]-ridge[5],.48*(ridge[12]-ridge[17]))
        # Same summit positions and pitch, but a deep longitudinal gorge.
        gorge = section(low)
        np.testing.assert_array_equal(gorge[22:27],low[70,78:83])
        self.assertGreater(gorge[0],low[70,56]+450.)

    def test_oblique_beds_expose_treads_and_drops_on_a_mild_slope(self):
        z,x = np.indices((61,75),dtype="f")
        z,x = (z-30)*80.,(x-37)*80.
        h = 2290.+.52*x+.033*z
        delta = rg._shape(h,80.,z,x,np.ones_like(h))
        grade = np.gradient(h+delta,80.,axis=1)[8:-8,10:-10]
        self.assertGreater(grade.min(),0.)
        self.assertGreater(np.count_nonzero(grade < .31),.30*grade.size)
        self.assertGreater(np.count_nonzero(grade > .86),.14*grade.size)

    def test_a_rising_flank_gets_a_long_brow_without_an_extra_peak(self):
        z,x = (np.indices((121,121),dtype="f")-60.)*80.
        h = 2650.+.90*z+680.*np.exp(-((x/532.)**2+(z/805.)**2))
        self.assertGreater(np.diff(h[:,60]).min(),0.)
        wall = rg.gaussian_filter(h,205./80.)
        foot = rg.gaussian_filter(h,619./80.)
        delta = rg._spurs(h,wall,foot,80.,np.ones_like(h))
        # A descending ledge reaches beyond the broad nose, scoured
        # sides expose the rib, and the slope stays open downhill.
        self.assertGreater(delta[56,60],155.)
        self.assertLess(min(delta[60,56],delta[60,64]),-146.)
        section = np.diff((h+delta)[51:69,60])/80.
        self.assertGreater(section.min(),0.)
        self.assertGreater(section[:4].mean(),1.50)
        self.assertLess(np.ptp(section[6:14]),.01)
        np.testing.assert_array_equal(delta[49:72,14:26],0.)

    def test_foothills_break_twice_without_reversing_a_planar_descent(self):
        z,x = np.indices((131,141),dtype="f")
        z,x = (z-65.)*80.,(x-70.)*80.
        for grade in (.18,.28,.44,.56,.68,.87):
            h = 1075.+grade*x
            delta = rg._shape(h,80.,z,x,rg._ramp(530.,875.,h))
            actual = np.gradient(h+delta,80.,axis=1)
            self.assertGreater(actual[(h>480.) & (h<1830.)].min(),0.)
            if grade == .44:
                steep = actual[65,(h[65]>480.) & (h[65]<1830.)] > .93
                self.assertEqual(np.count_nonzero(steep & ~np.roll(steep,1)),2)

    def test_connected_thalweg_and_fan_at_two_resolutions(self):
        # One winding hollow interrupted by a shallow sill. Same metric
        # source, different sampling. The active thalweg must keep falling.
        for pitch in (80.,120.):
            z,x = np.indices((int(7520/pitch),int(8080/pitch)),dtype="f")*pitch
            course = x-4000.-390.*np.sin(z/1350.)
            plain = 390.+.57*z
            hollow = 525.*np.exp(-(course/825.)**2)*rg._ramp(700.,1800.,z)
            sill = 315.*np.exp(-((z-3720.)/183.)**2)
            height = plain+sill-hollow
            gate = rg._ramp(530.,875.,height)
            gate[:2] = gate[-2:] = 0.
            gate[:,:2] = gate[:,-2:] = 0.
            ((path,area),) = rg._catchments(height,pitch,gate)
            self.assertGreater(area,1.e6)
            delta = rg._troughs(height,pitch,gate)
            np.testing.assert_array_equal(delta,rg._troughs(height,pitch,gate))
            np.testing.assert_array_equal(delta[gate==0.],0.)
            axis = tuple(path.T)
            self.assertGreater(np.diff(height[axis]).max(),5.)
            self.assertLessEqual(np.diff((height+delta)[axis]).max(),-.070*pitch)
            self.assertFalse((delta[axis]>0.).any())
            self.assertEqual(delta[axis][-1],0.)
            self.assertGreater(np.count_nonzero(delta>25.)*pitch**2,3.e5)
            self.assertLessEqual(delta[delta>0.].sum(),-.451*delta[delta<0.].sum())
            self.assertGreater(np.count_nonzero(delta< -50.)*pitch**2,1.e6)
            self.assertLess(np.count_nonzero(delta< -50.)*pitch**2,3.e6)
            self.assertFalse(rg._troughs(plain,pitch,gate).any())
            self.assertFalse(rg._troughs(height+4.*sill,pitch,gate).any())
            self.assertFalse(rg._troughs(height,pitch,gate,np.zeros_like(height)).any())

    def test_coarse_and_low_relief_get_no_troughs(self):
        z,x = np.indices((57,61),dtype="f")
        h = 180.+84.*z-495.*np.exp(-((x-32.)/6.)**2)
        gate = np.ones_like(h)
        self.assertFalse(rg._troughs(h,240.,gate).any())
        self.assertFalse(rg._troughs(.36*h,80.,gate).any())
        self.assertFalse(rg._troughs(h,80.,0.*gate).any())

    def test_invalid_or_level_sources(self):
        flat = np.full((161,191),3200.,"f")
        self.assertFalse(rg.uplift(flat,80.,1000.,272.).any())
        for height,pitch in ((flat,0.),(flat,-1.),(flat*np.nan,80.),(flat[0],80.)):
            with self.assertRaises(ValueError):
                rg.uplift(height,pitch,1000.,272.)

    def test_snow_clings_to_high_shoulders_but_not_sheer_faces(self):
        normal = np.uint8([[[239,127],[255,127],[127,127],[127,127]]])
        light = np.uint8([[[255,255,255,127]]*4])
        level = np.float32([[2100.,2100.,-2300.,2100.]])
        late = hz.ice_share(normal,light,level)
        ice = hz.ice_share(normal,light,level,alpine=True)
        self.assertGreater(ice[0,0],late[0,0]+.45)
        self.assertEqual(ice[0,1],0.)
        self.assertEqual(ice[0,2],0.)
        self.assertGreater(ice[0,3],.98)


    def test_tilted_summit_pair_widens_one_crown_and_recedes_on_the_other(self):
        z,x = (np.indices((117,125),dtype="f")-58)*80.
        h = (3910.+1540.*np.exp(-((x+1440.)/925.)**2-(z/797.)**2)
             +1950.*np.exp(-((x-1440.)/905.)**2-(z/997.)**2))
        gate = np.ones_like(h)
        prior = np.zeros_like(h)
        links = []
        rg._divide(h,prior,80.,gate,coordinates=(z,x),links=links)
        self.assertEqual(len(links),1)
        original = h+prior
        after = h+rg._shape(h,80.,z,x,gate)
        # The high crown moves down strike and occupies a wider area.
        self.assertGreater(np.unravel_index(after.argmax(),h.shape)[1],78)
        self.assertGreater(np.count_nonzero(after>after.max()-215.),
                           2*np.count_nonzero(original>original.max()-215.))
        self.assertLess(after[58,40],original[58,40]-205.)
        self.assertGreater(after[58,81],original[58,81]+220.)
        self.assertLess(after[58,58],min(after[58,40],after[58,81])-130.)
        self.assertTrue(np.isfinite(after).all())
        # An entrenched chasm must never acquire a suspended slab.
        deep = h-2850.*np.exp(-((x+80.)/636.)**2)
        links = []
        rg._divide(deep,np.zeros_like(h),80.,gate,coordinates=(z,x),links=links)
        self.assertEqual(links,[])

    def test_wedge_reshapes_the_weaker_crown_only(self):
        z,x = (np.indices((117,125),dtype="f")-58)*80.
        h = (3910.+1540.*np.exp(-((x+1440.)/925.)**2-(z/797.)**2)
             +1950.*np.exp(-((x-1440.)/905.)**2-(z/997.)**2))
        gate = np.ones_like(h)
        prior = rg._shape(h,80.,z,x,gate,rugged=False)
        wedge = rg._shape(h,80.,z,x,gate,rugged=True)
        change = wedge-prior
        self.assertGreater(change[58,43],200.)
        self.assertLess(change[58,35],-200.)
        self.assertLess(change[58,53],-200.)
        np.testing.assert_array_equal(wedge[x>890.],prior[x>890.])

    def test_open_slot_tracks_bank_strength_and_respects_mask(self):
        z,x = np.indices((86,95),dtype="f")*80.
        x -= 47*80.
        z -= 3400.
        floor = 1270.+.07*z
        banks = np.minimum(1720.,2.9*abs(x)+.56*x)*np.exp(-(z/1290.)**2)
        rock = floor+banks
        gate = np.ones_like(rock)
        self.assertFalse(rg._gorges(floor,80.,gate).any())
        self.assertFalse(rg._gorges(floor+.08*banks,80.,gate).any())
        cut = rg._gorges(rock,80.,gate)
        self.assertGreater(np.count_nonzero(cut>200.),100)
        self.assertGreater(cut[:,:47].sum(),1.4*cut[:,48:].sum())
        reverse = rg._gorges(rock[:,::-1],80.,gate)[:,::-1]
        np.testing.assert_allclose(reverse,cut,atol=.01)
        gate[:,:44] = 0.
        self.assertFalse(rg._gorges(rock,80.,gate)[:,:44].any())

    def test_low_outlet_and_no_parallel_trench_in_a_single_valley(self):
        z,x = np.indices((86,95),dtype="f")*80.
        x -= 47*80.
        for grade,low in ((.14,True),(.39,False)):
            rock = 610.+grade*z+780.*(1.-np.exp(-(x/720.)**2))
            gate = np.ones_like(rock)
            paths = list(rg._routes(rock,80.,gate,None,True))
            self.assertEqual(len(paths),1)
            path,area,lower = paths[0]
            self.assertEqual(lower,low)
            delta = rg._troughs(rock,80.,gate,rugged=True)
            self.assertLess(delta.min(),-115.)
            self.assertGreater(delta.max(),20.)
            self.assertTrue((delta>=-.27*rock-.001).all())
            bed = (rock+delta)[tuple(path.T)]
            self.assertLess(np.diff(bed).max(),-rg._FALL*80.+.002)
            classic = rg._troughs(rock,80.,gate,rugged=False)
            if low:
                self.assertFalse(classic.any())
                self.assertLessEqual(bed[-1],790.)
            else:
                np.testing.assert_array_equal(delta,classic)

    def test_small_and_rectangular_surveys_protect_the_playing_surface(self):
        for nz,nx in ((40,40),(48,80),(152,204),(204,152)):
            z,x = np.indices((nz,nx),dtype="f")
            edge = np.minimum.reduce((z,x,nz-1-z,nx-1-x))*80.
            reach = np.maximum(abs(z-(nz-1)/2),abs(x-(nx-1)/2))*80.-8.*max(nx,nz)
            h = 272.+5780.*np.exp(-((x-.84*nx)/11.)**2-((z-.83*nz)/12.)**2)
            d = rg.uplift(h,80.,max(nx,nz)*16.,272.)
            self.assertFalse(d[(reach<=2700.)|(edge<=900.)].any())
            if min(nx,nz)<64:
                self.assertFalse(d.any())
            else:
                self.assertTrue(d.any())


if __name__ == "__main__":
    unittest.main()
