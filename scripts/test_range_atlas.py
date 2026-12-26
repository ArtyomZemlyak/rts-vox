"""Spatial review uses camera and survey metadata from the actual capture."""
from hashlib import sha256
from pathlib import Path
import tempfile
import unittest

import numpy as np

if __package__:
    from . import range_atlas as atlas, terrain_repeats as repeats
else:
    import range_atlas as atlas, terrain_repeats as repeats


class SpatialReview(unittest.TestCase):
    def test_runs_preserve_holes_and_point_up_the_z_axis(self):
        mask = np.array([[True,False,True],[False,True,True]])
        self.assertEqual(atlas.spans(mask), "M1 0h2v1h-2zM0 1h1v1h-1zM2 1h1v1h-1z")
        self.assertEqual(atlas.spans(mask&False), "")

    def test_frame_is_clipped_to_both_axes_and_positive_depth(self):
        camera = [0,0,0, 0,0,1, 200,90]
        grid = (np.array([[0,117,0,0,0.]]), np.array([[0,0,0,117,0.]]),
                np.array([[200,200,-200,200,200.]]))
        size = (100,100)
        self.assertEqual(atlas.footprint(camera,size,grid,1.),"M0 0h1v1h-1zM4 0h1v1h-1z")
        with self.assertRaisesRegex(ValueError,"behind"):
            repeats.projection(camera,size,*grid)
        camera[6]=0
        self.assertEqual(atlas.footprint(camera,size,grid,1.),"M0 0h2v1h-2zM3 0h2v1h-2z")
        with self.assertRaisesRegex(ValueError,"beyond"):
            repeats.projection(camera,size,410.,0.,200.)
        self.assertEqual(repeats.projection(camera,size,0.,0.,200.),(49.5,49.5))

    def test_overview_extends_near_only_when_needed(self):
        camera = [6528,5929,-5471, 5057,-354,4607, 9850,40]
        self.assertLess(atlas.clip_near(camera,7268,10000),0)
        camera[6] = 590
        self.assertEqual(atlas.clip_near(camera,7268,10000),1)
        camera[6] = 0
        self.assertEqual(atlas.clip_near(camera,7268,10000),1)

    def test_atlas_requires_the_same_field_and_an_explicit_pose_in_every_pair(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work)/"ground.bin"
            path.write_bytes(b"fixture")
            view = dict(camera=[10,20,30, 40,0,0, 590,40],dimensions="1920,1080",
                        source="scene",survey=sha256(path.read_bytes()).hexdigest())
            ok = {"a":(None,view)}
            for bad in (dict(camera=None),dict(survey="0"*64),dict(source="snapshot")):
                with self.subTest(bad=bad), self.assertRaisesRegex(ValueError,"Unverified"):
                    atlas.build(path,[ok,{"b":(None,{**view,**bad})}])
            with self.assertRaisesRegex(ValueError,"Truncated"):
                atlas.build(path,[ok])


if __name__ == "__main__":
    unittest.main()
