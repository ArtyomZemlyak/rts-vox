"""Camera and input checks without a game process or GPU."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np
from PIL import Image

if __package__:
    from . import world_proof as proof
    from .terrain_repeats import projection
else:
    import world_proof as proof
    from terrain_repeats import projection

ws = proof.ws


class ProofCameras(unittest.TestCase):
    def setUp(self):
        shape = (36, 58)
        self.terrain = ws.Terrain(42, np.full(shape, 280., dtype="f"), np.zeros(shape, "u2"),
                                  np.zeros(shape, "u2"), np.zeros(shape, "u2"), [])
        self.layers = np.zeros((len(ws.LAYERS), *shape, 4), dtype="u1")
        self.before = ws.encode(self.terrain, self.layers)

    def test_road_routes_preserve_the_old_shallow_view_and_match_flat_road_centres(self):
        names = ["ford", "rut", "rutside", "gravel", "slip", "reedflat", "marsh"]
        shots = proof.route_for(names)
        self.assertEqual(list(shots), names)
        self.assertEqual(shots["marsh"], (3700,342,4170,3550,321,4260,0,50))
        self.assertNotEqual(shots["reedflat"], shots["marsh"])
        # These low views must include their chosen patch in the lower
        # part of the window. Exact eye positions alone don't guarantee it.
        for key, x, z in (("ford", 4200, 3345), ("rut", 6653, 5155),
                          ("rutside", 5424, 6597), ("gravel", 5424, 6597),
                          ("slip", 5701, 6468)):
            camera = shots[key]
            row, _ = projection(camera, (1920, 1080), x, 272, z)
            self.assertTrue(540 < row < 1040, key)
            self.assertEqual(camera[6], 0, key)
            self.assertGreater(camera[1], 272, key)

    def test_map_review_keeps_the_opposing_slopes_and_the_actual_game_angle(self):
        route = proof.route_for(route="review")
        self.assertEqual(next(iter(route)), "full")
        self.assertIn("eastspur", route)
        self.assertIn("westpass", route)
        self.assertIn("westpit", route)
        from math import atan2, degrees, hypot
        span = proof.route_for(route="gameplay")
        self.assertEqual(len(span), 17)
        for key in ("full","tour","shooter","westpit","eastspur","westpass","shelf"):
            ex,ey,ez,x,y,z,height,_ = route[key]
            self.assertEqual(span[key], route[key])
            self.assertGreater(height,0.)
            self.assertAlmostEqual(degrees(atan2(ey-y,hypot(ex-x,ez-z))),
                                   degrees(atan2(692,hypot(162,1110))),places=3)
        skyline = proof.route_for(route="skyline")
        self.assertTrue(all(v[6]==0 for v in skyline.values()))
        self.assertTrue(set(skyline).isdisjoint(span))
        with self.assertRaises(ValueError):
            proof.route_for(route="misspelled")
        with self.assertRaises(ValueError):
            proof.route_for(["westpit"],route="review")
        with self.assertRaises(ValueError):
            proof.route_for(cameras=["10,11,12,9,0,9,0,40"],route="review")

    def test_spruce_revisits_the_same_crowns_then_samples_the_meadow(self):
        path = proof.route_for(route="spruce")
        self.assertEqual(list(path)[:6], ["sprucerow", "sprucefar", "sprucenear",
                                          "sprucemid", "spruceback", "spruceagain"])
        self.assertEqual(path["sprucefar"], path["spruceback"])
        self.assertEqual(path["sprucenear"], path["spruceagain"])
        self.assertEqual([p[6] for p in list(path.values())[6:]], [1210,1300,1525])
        self.assertEqual(len({tuple(p[3:6]) for p in path.values()}), 1)

    def test_forest_returns_measure_camera_history_inside_each_flight(self):
        path = proof.route_for(route="forest")
        self.assertEqual(len(path), 16)
        self.assertEqual(len({p[:6]+p[7:] for p in path.values()}), 1)
        self.assertEqual([p[6] for p in path.values()],
                         [1965,1380,795,1380,1380,2800,1380,1190,960,795,640,520,640,795,960,1190])
        with TemporaryDirectory() as name:
            folder = Path(name)
            for key in path:
                a = np.zeros((8, 12, 4), dtype="u1")
                if key == "wideout":
                    a[0, 0, 0] = 9
                    a[4, 6, 2] = 10
                    a[0, 1, 0] = 255
                    a[:, :, 3] = 255
                Image.fromarray(a).save(folder/f"{key}.png")
            rows = proof.return_deltas(path, folder)
            self.assertEqual(rows["wideout"]["previous"], "widepan")
            self.assertEqual(rows["wideout"]["above_9"], 2)
            self.assertEqual(rows["wideout"]["centre_above_9"], 1)
            self.assertEqual(rows["widerepeat"]["above_9"], 2)
            self.assertEqual(rows["widein"]["above_9"], 0)
            self.assertEqual(rows["wide795b"]["previous"], "wide790")
            self.assertEqual(rows["wide640b"]["previous"], "wide640")
            self.assertNotIn("widefar", rows)
            Image.new("RGB", (4, 8)).save(folder/"wideout.png")
            with self.assertRaisesRegex(ValueError, "dimensions"):
                proof.return_deltas(path, folder)

    def test_named_and_manual_routes_preserve_angles_and_order(self):
        self.assertIsNone(proof.route_for())
        names = ["toe", "yard", "mirrorbase", "path", "plateau", "southwide", "eagle"]
        extra = proof.route_for(names)
        self.assertEqual(list(extra), names)
        self.assertEqual(extra["toe"], (678,316,262,415,315,591,0,44))
        self.assertEqual(extra["eagle"][6], 12500)
        names = ["glade", "basin", "pond"]
        shots = proof.route_for(names)
        self.assertEqual(list(shots), names)
        self.assertEqual(shots["basin"], proof.VIEWS["basin"][1])
        a = "200,1200,160,50,360,240,480,38"
        b = "60,1100,10,250,513,50,0,45"
        route = proof.route_for(cameras=[a, b])
        self.assertEqual(list(route), ["view-01", "view-02"])
        self.assertEqual(route["view-01"][-2:], (480, 38))
        self.assertEqual(route["view-02"][-2:], (0, 45))
        for args in [(["pond", "pond"], []), (["typo"], []), (names, [a])]:
            with self.assertRaises(ValueError):
                proof.route_for(*args)
        for text in ["1", "nan,1100,10,250,513,50,0,45", a[:-2]+"95",
                     a.replace("480","-1"), "1,200,0,1,7,0,0,47"]:
            with self.assertRaises(ValueError):
                proof.route_for(cameras=[text])

    def test_isolated_wet_cells_set_target_height_for_optics_only(self):
        self.layers[6, 8:16, 11:20] = 77
        self.terrain.water[12, 16] = 318
        stats, mask = proof.changes(self.before, ws.encode(self.terrain, self.layers), self.terrain)
        self.assertEqual(stats["cells"], 8*9)
        self.assertEqual(stats["focus"], 1)
        self.assertEqual(set(stats["fields"]), set(ws.LAYERS[6]))
        views = proof.cameras(self.terrain, mask)
        self.assertEqual(set(views), {"top", "slope", "reverse"})
        for pose in views.values():
            self.assertEqual(pose[3:6], (264,318,200))
            self.assertGreater(pose[1], 318)
        self.layers[2, 8:16, 11:20, 2] = 1
        stats, mask = proof.changes(self.before, ws.encode(self.terrain, self.layers), self.terrain)
        self.assertEqual(stats["focus"], 8*9)
        self.assertEqual(proof.cameras(self.terrain, mask)["top"][4], 280)

    def test_never_place_oblique_camera_outside_map(self):
        for row, col in ((0,0), (0,-1), (-1,0), (-1,-1)):
            mask = np.zeros_like(self.terrain.height, bool)
            mask[row,col] = True
            views = proof.cameras(self.terrain, mask)
            self.assertIn("top", views)
            for x, y, z, *_ in views.values():
                self.assertTrue(0 <= x < 58*16 and 0 <= z < 36*16 and y > 280)

    def test_outer_cells_frame_a_mountain_and_never_aim_at_a_matching_soil_texel(self):
        self.layers[11, 12, 49, :2] = [8, 3]
        after = ws.encode(self.terrain, self.layers)
        impact, mask = proof.changes(self.before, after, self.terrain)
        self.assertEqual((impact["cells"], impact["exterior_cells"]), (1, 1))
        self.assertFalse(mask.any())
        shots = proof.exterior_cameras(self.terrain, self.before, after)
        self.assertEqual(set(shots), {"rim-east"})
        x,y,z,cx,cy,cz,span,_ = shots["rim-east"]
        self.assertTrue(0 < x < 58*16 and 0 < z < 36*16 and y > 280)
        self.assertEqual((cx, cy, cz, span), (49.5*80-2*58*16,776,12.5*80-2*36*16,0))
        self.layers[12, 12, 49, 3] = 50
        mixed = ws.encode(self.terrain, self.layers)
        stats, mask = proof.changes(self.before, mixed, self.terrain)
        self.assertEqual((stats["cells"], int(mask.sum())), (2,1))

    def test_unwrapped_strip_differences_stay_out_of_play(self):
        # Column 30, row 6 of the right-hand strip, not a playable cell.
        shape = (52,58)
        self.terrain = ws.Terrain(42,np.full(shape,280.,dtype="f"),np.zeros(shape,"u2"),
                                  np.zeros(shape,"u2"),np.zeros(shape,"u2"),[])
        self.layers = np.zeros((len(ws.LAYERS),*shape,4),dtype="u1")
        self.before = ws.encode(self.terrain,self.layers)
        self.layers[13,3*(52//4)+6,30,:2] = [8,3]
        after = ws.encode(self.terrain, self.layers)
        stats, mask = proof.changes(self.before, after, self.terrain)
        self.assertFalse(mask.any())
        self.assertEqual(stats["exterior_cells"], 1)
        shots = proof.exterior_cameras(self.terrain,self.before,after)
        self.assertEqual(set(shots),{"rim-east"})
        x,y,z,cx,cy,cz,span,_ = shots["rim-east"]
        self.assertEqual((cx,cy,span), (64*16,776,0))
        self.assertTrue(0<cz<52*16)

    def test_exterior_light_without_geometry_changes_gets_its_own_cameras(self):
        shape = (52,58)
        t = ws.Terrain(42,np.full(shape,280.,dtype="f"),np.zeros(shape,"u2"),
                       np.zeros(shape,"u2"),np.zeros(shape,"u2"),[])
        for n in (16,18):
            layers = np.zeros((n,*shape,4),dtype="u1")
            layers[13,3*(52//4)+6,30,:2] = [8,3]
            layers[11,2,27,:2] = [41,1]
            before = ws.encode(t,layers)
            for k in range(n-2,13,-2):
                layers[k,2,27,0] = 77
                layers[k+1,3*(52//4)+6,30,2] = 71
                after = ws.encode(t,layers)
                stats, focus = proof.changes(before, after, t)
                self.assertFalse(focus.any())
                self.assertEqual(stats["exterior_cells"], 2)
                self.assertEqual(stats["cells"], 2)
                shots = proof.exterior_cameras(t,before,after)
                self.assertEqual(set(shots),{"rim-east","rim-north"})
                self.assertEqual(shots["rim-east"][3:5], (64*16,776))
                self.assertEqual(shots["rim-north"][4], 297)

    def test_ground_succession_is_interior_even_after_the_four_crag_quadrants(self):
        shape = (52,58)
        t = ws.Terrain(42,np.full(shape,280.,dtype="f"),np.zeros(shape,"u2"),
                       np.zeros(shape,"u2"),np.zeros(shape,"u2"),[])
        layers = np.zeros((23,*shape,4),dtype="u1")
        before = ws.encode(t,layers)
        layers[22,4,36,:] = (255,255,90,110)
        layers[22,21,5,1] = 62
        after = ws.encode(t,layers)
        self.assertEqual(after[:8],b"RTSVGS09")
        stats, mask = proof.changes(before,after,t)
        self.assertEqual(stats["exterior_cells"],0)
        self.assertEqual(stats["cells"],2)
        self.assertEqual(stats["fields"],dict(woodland=1,seep=2,shingle=1,sage=1))
        self.assertEqual(np.argwhere(mask).tolist(),[[4,36],[21,5]])
        self.assertEqual(proof.exterior_cameras(t,before,after),{})

        extended = np.concatenate((layers,np.zeros_like(layers[:1])))
        base = ws.encode(t,extended)
        extended[23,4,36,:] = (1,2,3,4)
        extended[22,4,36,0] = 0
        extended[23,30,51,3] = 120
        new = ws.encode(t,extended)
        stats, mask = proof.changes(base,new,t)
        self.assertEqual(stats["fields"],dict(woodland=1,scarp=1,fresh_break=1,
                                              block_fan=1,silt_fan=2))
        self.assertEqual(np.argwhere(mask).tolist(),[[4,36],[30,51]])
        self.assertEqual(stats["exterior_cells"],0)

    def test_quadrants_target_the_real_slope_and_count_shared_samples_once(self):
        shape = (52,58)
        t = ws.Terrain(42,np.full(shape,280.,dtype="f"),np.zeros(shape,"u2"),
                       np.zeros(shape,"u2"),np.zeros(shape,"u2"),[])
        layers = np.zeros((22,*shape,4),dtype="u1")
        before = ws.encode(t,layers)
        # North and west touch two quadrants. South is unique to the finer
        # grid. East also changes on the original light and height planes.
        layers[18,5,57,:2] = layers[19,5,0,:2] = [8,3]
        layers[18,51,2,:2] = layers[20,0,2,:2] = [9,3]
        layers[21,48,6,:2] = [10,3]
        layers[21,3,55,:2] = layers[11,27,56,:2] = [11,3]
        layers[14,27,56,2] = 45
        after = ws.encode(t,layers)
        stats, mask = proof.changes(before,after,t)
        self.assertFalse(mask.any())
        self.assertEqual((stats["cells"],stats["exterior_cells"]),(4,4))
        shots = proof.exterior_cameras(t,before,after)
        self.assertEqual({name: pose[3:6] for name,pose in shots.items()},
                         {"rim-north": (464,776,-1424), "rim-west": (-1736,777,416),
                          "rim-south": (704,778,2336), "rim-east": (2664,779,536)})

    def test_legacy_pairs_use_only_their_own_planes(self):
        def pack(magic,n):
            header = list(ws.HEADER.unpack_from(self.before))
            header[0],header[4] = magic,n
            payload = self.layers[:n].tobytes()
            raw = ws.HEADER.pack(*header)
            header[8] = ws.checksum(raw[:40],raw[48:],payload)
            return ws.HEADER.pack(*header)+payload
        for version,count in enumerate((6,7,8),1):
            magic = f"RTSVGS0{version}".encode()
            self.layers.fill(0)
            first = pack(magic,count)
            self.layers[count-1,2,2,0] = 5
            edit, mask = proof.changes(first, pack(magic,count), self.terrain)
            self.assertTrue(mask[2,2])
            self.assertEqual(edit["fields"],{ws.LAYERS[count-1][0]:1})
            with self.assertRaises(ValueError):
                proof.changes(first,self.before,self.terrain)

    def test_noop_different_light_or_different_scene_not_a_paint_comparison(self):
        with self.assertRaisesRegex(ValueError, "identical"):
            proof.changes(self.before, self.before, self.terrain)
        self.layers[1, 0, 0, 3] = 1
        other = ws.encode(self.terrain, self.layers, suns=((.4,1.),(.2,2.)))
        with self.assertRaisesRegex(ValueError, "same map"):
            proof.changes(self.before, other, self.terrain)
        self.terrain.key += 1
        with self.assertRaisesRegex(ValueError, "same map"):
            proof.changes(self.before, ws.encode(self.terrain, self.layers), self.terrain)

    def test_count_pixels_once_and_avoid_unsigned_wraparound(self):
        with TemporaryDirectory() as tmp:
            a, b = Path(tmp)/"a.png", Path(tmp)/"b.png"
            Image.new("RGB", (4,1), (255,0,14)).save(a)
            im = Image.new("RGB", (4,1), (255,0,14))
            im.putpixel((0,0), (0,255,255))
            im.putpixel((1,0), (243,12,2))
            im.putpixel((2,0), (255,0,27))
            im.save(b)
            result = proof.difference(a,b)
            self.assertEqual((result["changed"],result["pixels"]), (2,4))
            self.assertAlmostEqual(result["mean_rgb_delta"], (255*2+241+36+13)/12, places=5)


if __name__ == "__main__":
    unittest.main()
