"""Spatial invariants of the two serviced pads and the untouched field."""
import unittest
import numpy as np

if __package__:
    from . import range_yard as yard
else:
    import range_yard as yard


class ServiceRoads(unittest.TestCase):
    def test_runout_never_draws_a_circle_and_distance_stays_metric(self):
        z, x = np.indices((141,321),dtype="f")
        value,fade = yard.sweep(x-40,z-70,((0.,0.),(240.,0.)),(40.,40.))
        self.assertTrue(np.all(fade[:,:41] == 0))
        self.assertTrue(np.all(fade[:,280:] == 0))
        self.assertEqual(value[70,150],1.)
        self.assertEqual(value[86,150],.75)
        self.assertEqual(fade[70,150],1.)
        self.assertEqual(fade[70,60],.5)
        self.assertFalse(value[6].any())
        self.assertFalse(value[134].any())

    def test_clearances_and_mask_orientation(self):
        x,z = np.array([(900,1000),(1900,1000),(1450,1450),(1900,1700),(1500,1900),
                        (1100,1900),(5640,3790),(550,1860),(1600,1342)],"f").T
        a = yard.service_fields(x,z,10000)
        b = yard.service_fields(10000-x,10000-z,10000)
        np.testing.assert_array_equal(a[:,[0,3]], b[:,[0,3]])
        self.assertTrue(np.all(a[:6,3] == 1))
        self.assertFalse(a[6:8].any())
        self.assertFalse(a[:4,0].any())
        growth,clear = yard.ecology(x,z,10000,a)
        self.assertFalse(growth[:6].any())
        self.assertTrue(np.all(clear[:6] == 1))
        self.assertEqual(clear[6],0.)

    def test_through_route_ends_on_gravel_and_never_closes_behind_the_yard(self):
        x,z = yard.curve(yard.HAUL).T
        self.assertGreater(np.hypot(x[-1]-x[0],z[-1]-z[0]),1000)
        np.testing.assert_array_equal(yard.hardstands(x[[0,-1]],z[[0,-1]]),[1.,1.])
        xx = np.arange(1200.,1840.,10.)
        zz = np.full_like(xx,1233.)
        self.assertFalse(yard.service_fields(xx,zz,10000)[:,0].any())

    def test_routes_stay_near_their_own_map_corners(self):
        z,x = np.indices((625,625),dtype="f")*16+8
        mask = yard.service_fields(x,z,10000)
        self.assertEqual(mask.dtype,np.float32)
        self.assertTrue(np.all((mask>=0.) & (mask<=1.)))
        self.assertFalse(mask[(x>2700)&(x<7300)].any())
        self.assertFalse(mask[(z>2700)&(z<7300)].any())
        self.assertFalse(mask[(x>7300)&(z<2700)].any())
        np.testing.assert_array_equal(mask[:,:,0],mask[::-1,::-1,0])
        np.testing.assert_array_equal(mask[:,:,3],mask[::-1,::-1,3])
        self.assertTrue(np.any(mask[:,:,1]!=mask[::-1,::-1,1]))
        self.assertTrue(np.all(mask[mask[:,:,2]>0,1]>0))
        growth,clear = yard.ecology(x,z,10000,mask)
        self.assertTrue(np.all((clear>=0.)&(clear<=1.)))
        self.assertFalse(growth[clear==1.].any())
        self.assertFalse(growth[(x>2830)&(x<7170)].any())

    def test_sentry_access_and_tank_departure_have_no_isolated_aprons(self):
        # Four-way connectivity over the baked grid. All paths must lead
        # back to the loading yard at both ends of the valley.
        from scipy.ndimage import label

        z,x = np.indices((160,160),dtype='f') * 16 + 8
        for sign in [1,-1]:
            a,b = (x,z) if sign == 1 else (10000-x,10000-z)
            lane,spur,fade,apron = np.moveaxis(yard.service_fields(a,b,10000),-1,0)
            joined = np.maximum.reduce((apron,lane,spur*fade))
            zones,_ = label(joined > .36)
            home = zones[1000//16,900//16]
            self.assertNotEqual(home,0)
            for u,v in [(1900,1000),(1100,1900),(1500,1900),(1600,1900),
                        (1700,1900),(1800,2100),(2000,2100),(2200,1400),(1400,2200)]:
                self.assertEqual(zones[v//16,u//16],home,(sign,u,v))
                self.assertEqual(apron[v//16,u//16],1.,(sign,u,v))
            self.assertGreater(float((spur*fade)[2088//16,1368//16]),.52)
            self.assertEqual(float(joined[550//16,1200//16]),0.)


if __name__ == "__main__":
    unittest.main()
