"""Surface-only orthographic checks for the relief comparison."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np
from PIL import Image

if __package__:
    from . import range_relief as relief, terrain_repeats
else:
    import range_relief as relief, terrain_repeats


class ReliefCases(unittest.TestCase):
    def test_selects_first_wall_and_does_not_bridge_a_hidden_valley(self):
        y = np.array([0.,2.,6.,2.,1.,9.,8.])
        target = np.array([-3.,1.,5.,6.,7.,8.,9.,15.])
        indices = relief.first_crossing(y,target)
        np.testing.assert_allclose(indices,[np.nan,.5,1.75,2.,4.75,4.875,5.,np.nan])
        y[0] = -1.e6
        self.assertTrue(np.isnan(relief.first_crossing(y,target)[1]))

    def test_points_reproject_to_their_original_pixels_on_a_tilted_plane(self):
        class Plane:
            def at(self,x,z):
                return 330.+.12*x+.08*z

        for key in ("p14","w22","r23","e22","shooter",*relief.range_views.ROUTES["cuts"],
                    *relief.range_views.ROUTES["headland"]):
            cam = relief.range_views.STUDY_VIEWS[key][1]
            x,y,z = relief.surface(Plane(),(0.,900.),cam,192)
            self.assertTrue(np.isfinite(y).all(),key)
            np.testing.assert_allclose(y,330.+.12*x/16.+.08*z/16.,atol=.001)
            row,col,_ = terrain_repeats.projected_pixels(cam,(192,108),x,y,z)
            expected = np.indices(y.shape)
            np.testing.assert_allclose([row,col],expected,atol=.001)

    def test_camera_and_output_contract(self):
        bad = ((),(1.,1.,0.,0.,0.,0.,0.,45.), (1.,-2.,0.,0.,0.,0.,4.,45.),
               (0.,1.,0.,0.,0.,0.,4.,45.))
        for pose in bad:
            with self.assertRaises(ValueError):
                relief.surface(None,(0.,550.),pose,160)
        current = relief.range_views.ROOT/"data/asset-studio/world/range-ground.bin"
        with TemporaryDirectory() as work:
            folder = Path(work)/"preview"
            with self.assertRaises(ValueError):
                relief.publish(current,folder,["full","skyline"],128)
            self.assertFalse(folder.exists())
            relief.publish(current,folder,["p14","p14"],128)
            with Image.open(folder/"p14.jpg") as image:
                self.assertEqual(image.size,(128,72))
                self.assertGreater(np.asarray(image).std(),10.)


if __name__ == "__main__":
    unittest.main()
