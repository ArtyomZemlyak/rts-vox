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
        # Trace a ring across the connected shoulders. A cone, a single
        # ridge or uniform sharpening cannot create these separate arms.
        arms = np.zeros_like(terrain)
        rg._divide(terrain-272.,arms,80.,np.ones_like(terrain))
        a = np.arange(160)*(2.*np.pi/160)
        off = np.rint(np.stack((np.cos(a),np.sin(a)))*15).astype(int)
        high = arms[198+off[0],112+off[1]]>80.
        self.assertGreaterEqual(np.count_nonzero(high & ~np.roll(high,1)),4)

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


if __name__ == "__main__":
    unittest.main()
