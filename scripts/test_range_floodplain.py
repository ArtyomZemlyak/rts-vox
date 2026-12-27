"""Analytical controls for the ground-cover study. No game or external DEM."""
from tempfile import TemporaryDirectory
from pathlib import Path
import unittest
from unittest.mock import patch

import numpy as np

if __package__:
    from . import range_floodplain as fan
else:
    import range_floodplain as fan


class Floodplain(unittest.TestCase):
    def test_distinct_origins_and_pinned_bytes(self):
        image = fan.deposits()
        self.assertEqual(image.dtype, np.float32)
        self.assertEqual(image.shape, (4,1024,1024))
        self.assertTrue(np.all((image >= 0.) & (image <= 1.)))
        for i,channel in enumerate(image):
            # The masks need not be mutually exclusive. Each must still
            # identify its own patches on a mixed alluvial fan.
            self.assertGreater((channel > .46).sum(), 5000)
            for other in image[:i]:
                self.assertGreater(np.abs(channel-other).mean(), .018)
        with TemporaryDirectory() as work:
            different = Path(work)/'source.jpg'
            different.write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, "Unexpected floodplain"):
                fan.deposits(different)

    def test_one_projection_with_north_at_the_top(self):
        z,x = np.indices((33,33),dtype='f')
        u,v = (x+.5)/33., (z+.5)/33.
        study = np.stack((u,v,1.-u,1.-v))
        with patch.object(fan, "deposits", return_value=study):
            a,b,c,d = fan.register(x,z,32.)
        self.assertTrue(np.all(np.diff(a,axis=1) > 0.))
        self.assertTrue(np.all(np.diff(b,axis=0) < 0.))
        np.testing.assert_allclose(a+c,1.,atol=1.e-6)
        np.testing.assert_allclose(b+d,1.,atol=1.e-6)
        np.testing.assert_allclose([a[16,16],b[16,16]], [.500,.5035],atol=1.e-6)

    def test_seed_density_responds_to_the_stand_and_not_the_cliff(self):
        z = np.zeros((29,27),dtype='f')
        one = z+1.
        cover = np.stack((one,z,z,z))
        stone = np.stack((z,z,one,z))
        for field in [cover,stone]:
            np.testing.assert_array_equal(fan.nursery(z+.45,field,one,z),z+.45)
        self.assertGreater(fan.nursery(z+.45,cover,z,z).min(),.7)
        self.assertLess(fan.nursery(z+.45,stone,z,z).max(),.06)

    def test_steep_road_pad_shore_and_water_are_kept_clear(self):
        z,x = np.indices((65,61),dtype='f')
        empty = z*0.
        study = np.ones((4,65,61),dtype='f')
        service = np.zeros((65,61,4),dtype='f')
        service[3,:,3] = 1.
        service[5,:,0] = 1.
        service[6,:,1:3] = 1.
        def sample(height):
            return fan.ground(study,height,100.,16.,3.*z,service,(z==7).astype('f'),
                              z==8,empty,empty+.9)
        mixed = sample(100.+empty)
        np.testing.assert_array_equal(mixed[[0,1,2,3,5,6,7,8]],0.)
        # Each field must survive over a quiet part of the fan.
        self.assertGreater(mixed[23].min(),.1)
        np.testing.assert_array_equal(sample(100.+x*19.)[:,10:-10],0.)
        high = sample(250.+empty)
        np.testing.assert_array_equal(high[...,2],0.)
        self.assertLess(high[23,22,1],mixed[23,22,1])

    def test_meadow_and_bars_change_soil_and_blades_together(self):
        guides = np.eye(4,dtype='f')[None,:,:]
        zero = np.zeros_like(guides[...,0])
        base = zero+.25,zero+.1,zero+.05,zero+.4
        np.testing.assert_array_equal(fan.meadow(guides*0.,*base),base)
        turf,stone,damp,lee = fan.meadow(guides,*base)
        self.assertGreater(turf[0,1],turf[0,3])
        self.assertLess(turf[0,2],.04)
        self.assertGreater(stone[0,2],.2)
        self.assertGreater(damp[0,1],.6)
        self.assertGreater(lee[0,3],lee[0,2])
        self.assertTrue(np.all((turf>=0.)&(turf<=1.)))


if __name__ == "__main__":
    unittest.main()
