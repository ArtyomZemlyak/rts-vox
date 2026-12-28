"""Spatial review uses camera and survey metadata from the actual capture."""
from hashlib import sha256
from pathlib import Path
import tempfile
import unittest

import numpy as np

if __package__:
    from . import range_atlas as atlas, terrain_repeats as repeats, range_sightlines as sight
else:
    import range_atlas as atlas, terrain_repeats as repeats, range_sightlines as sight


class SpatialReview(unittest.TestCase):
    def test_solar_reach_distinguishes_near_cover_and_distant_ridges(self):
        h = np.full((96, 96), 272.)
        x, z = np.array([3]), np.array([1])

        def sample(angle=0.):
            return sight.solar_paths(h, 16., x, z, .2, angle)

        self.assertEqual(sample()[0]["peak_distance_dm"], [])
        h[32:36, :] = 448.  # 49.6-54.4 m, shadows the ground and 3 m, not 9 m.
        rows = sample()
        self.assertEqual([r["distant_shadow"] for r in rows], [1, 1, 0])
        self.assertEqual([r["missed"] for r in rows], [0, 0, 0])
        self.assertEqual(sample(np.pi)[0]["distant_shadow"], 0)
        h[9:13, :] = 356.
        self.assertEqual(sample()[0]["near_clear"], 0)
        self.assertEqual(sample()[0]["distant_shadow"], 0)
        with self.assertRaises(ValueError):
            sight.solar_paths(h, 16., x, z, 0., 0.)

    def test_sector_route_rotates_only_azimuth_and_covers_the_playable_basin(self):
        sector = sight.range_views.SECTOR_VIEWS
        self.assertEqual(len(sector),26)
        field = sight.range_views.ROOT/"data/asset-studio/world/range-ground.bin"
        _, terrain, top = atlas.read_relief(field.read_bytes())
        bounds = atlas.clip_tiles(terrain)
        axis = np.arange(20,10000,40)
        x,z = np.meshgrid(axis,axis)
        grid = (x, terrain.at(x/16.,z/16.),z)
        primary = np.zeros(x.shape,bool)
        directions = set()
        for key,(_,pose) in sector.items():
            bearing,reach = sight.rays(pose, grid, top, bounds)
            directions.add(bearing)
            self.assertAlmostEqual(bearing[1],692/np.hypot(162,1110),4)
            if key.startswith("p"):
                self.assertEqual(pose[6],2380)
                primary |= reach > 0.
        self.assertEqual(len(directions),4)
        self.assertTrue(primary.all())

    def test_extra_angles_keep_oblique_and_overhead_evidence_separate(self):
        names = sight.range_views.ROUTES["ravines"]
        self.assertEqual(len(names),5)
        self.assertEqual(names[-1],"mapdown")
        self.assertTrue(set(names).isdisjoint(sight.range_views.SECTOR_VIEWS))
        for key in (*names,*sight.range_views.ROUTES["landmarks"]):
            _,p = sight.range_views.STUDY_VIEWS[key]
            self.assertGreater(p[6],0.)
            a,b,c = np.subtract(p[:3],p[3:6])
            expected = 84. if key == "mapdown" else 31.6699
            self.assertAlmostEqual(np.degrees(np.arctan2(b,np.hypot(a,c))),expected,3)

    def test_guard_clips_off_axis_and_upward_cameras(self):
        grid = (np.array([500,500,500],float),np.array([500,600,300],float),np.array([0,0,0],float))
        camera = (500,1000,500,500,500,0,200,40)
        _,reach = sight.rays(camera,grid,1550.)
        self.assertTrue(reach[0]>0)
        self.assertEqual(reach[2],0.)
        for invalid in [(*camera[:6],0,40),(500,0,500,*camera[3:]),(500,1000,0,*camera[3:])]:
            with self.assertRaises(ValueError):
                sight.rays(invalid,grid,1550.)

    def test_ridge_behind_the_near_plane_cannot_hide_a_point(self):
        class Bank:
            def at(self,x,z):
                return np.where((x>=2)&(x<=3),70.,0.)
        grid = (np.array([0.,16.]),np.array([0.,50.]),np.array([0.,0.]))
        cut = sight.obstruction(Bank(),grid,(1,1,0),116,16)
        np.testing.assert_array_equal(cut,[32,16])
        near = sight.obstruction(Bank(),grid,(1,1,0),31,16)
        np.testing.assert_array_equal(near,[np.inf,16])
        reverse = sight.obstruction(Bank(),grid,(-1,1,0),116,16)
        self.assertTrue(np.all(np.isinf(reverse)))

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

    def test_capture_eye_moves_on_axis_before_clipping_the_western_headwall(self):
        view = sight.range_views.FOREST_VIEWS["widetop"][1]
        moved = atlas.framed_camera(view)
        np.testing.assert_allclose(moved[:3], [3192.600,1655.260,6205.147], atol=.002)
        self.assertEqual(moved[3:], view[3:])
        near = sight.range_views.FOREST_VIEWS["widepan"][1]
        self.assertEqual(atlas.framed_camera(near), near)
        perspective = (*view[:6],0,40)
        self.assertEqual(atlas.framed_camera(perspective), perspective)
        # Grazing views respect the 18,000 dm cap on distance to the target.
        flat = (25.,4.,1000., 25.,3.,0., 1200.,40.)
        shifted = atlas.framed_camera(flat)
        self.assertAlmostEqual(np.linalg.norm(np.subtract(shifted[:3],flat[3:6])),18000.)

    def test_reverse_sector_and_close_pan_do_not_start_inside_the_ridge(self):
        field = sight.range_views.ROOT/"data/asset-studio/world/range-ground.bin"
        _, terrain, top = atlas.read_relief(field.read_bytes())
        bounds = atlas.clip_tiles(terrain)
        cameras = {**sight.range_views.SECTOR_VIEWS, **sight.range_views.RETURN_VIEWS,
                   **sight.range_views.FOREST_VIEWS, **sight.range_views.SPRUCE_VIEWS}
        for key,(_,camera) in cameras.items():
            report = sight.near_margin(camera,terrain,top,bounds)
            self.assertEqual(report["under"],0,key)
            self.assertGreater(report["clearance_dm"],15.,key)
            if key == 'widetop':
                self.assertLess(report['near_dm'], -400.)
        for h in (590., 2380., 3030., 3760., 5100., 6700.):
            camera = [4475.493,2461.881,12217.176,4982.344,296.815,8744.31,h,40]
            margin = sight.near_margin(camera,terrain,top,bounds)
            self.assertEqual(margin["under"],0,h)
            self.assertGreater(margin["clearance_dm"],15.,h)
        for key in ["shooter","playhome","approach"]:
            camera = sight.range_views.PLAY_VIEWS[key][1]
            self.assertEqual(atlas.clip_near(camera,top,10000.,bounds),1.,key)
        reverse = sight.range_views.SECTOR_VIEWS["r23"][1]
        wide = atlas.clip_near(reverse,top,10000.,bounds,2.4)
        self.assertLessEqual(wide,atlas.clip_near(reverse,top,10000.,bounds,1.))

    def test_high_but_distant_granite_clears_the_field_at_the_default_pitch(self):
        field = sight.range_views.ROOT/"data/asset-studio/world/range-ground.bin"
        _, terrain, _ = atlas.read_relief(field.read_bytes())
        pitch = np.degrees(np.arctan2(692.,np.hypot(162.,1110.)))
        result = sight.skyline_margin(terrain,pitch)
        self.assertEqual(result["over_square"],0)
        self.assertGreater(result["clearance_m"],10.)
        self.assertGreater(sight.skyline_margin(terrain,18.)["over_square"],0)
        with self.assertRaises(ValueError):
            sight.skyline_margin(terrain,0.)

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
