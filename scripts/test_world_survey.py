"""Numerical tests for a small non-square scene, independent of any gallery."""
import math
import struct
import unittest

import numpy as np

if __package__:
    from . import world_survey as ws
else:
    import world_survey as ws


def sample_map():
    h = np.full((19, 37), 272, dtype=np.float32)
    return ws.Terrain(0xabcd, h, np.full_like(h, 7, dtype="u2"), np.zeros_like(h, dtype="u2"),
                      np.zeros_like(h, dtype="u2"), [])


class GroundFields(unittest.TestCase):
    def test_endian_and_axis_order_at_last_cell(self):
        raw = struct.pack("<8s4IQ", b"RTSVGSMP", 37, 19, 16, 1, 0xabcd)
        coeff = struct.pack("<iIiiii", 40, 2, 0, 0, 150, 100)
        fields = np.zeros((19, 37, 4), dtype="<u2")
        fields[-1, -1] = [777, 6, 780, 3]
        t = ws.Terrain.from_samples(raw + coeff + fields.tobytes())
        self.assertEqual(t.roads, [(40, [(0, 0), (150, 100)])])
        self.assertEqual(t.height.shape, (19, 37))
        self.assertEqual(t.water[-1, -1], 780)
        layers = ws.compile_layers(t)
        self.assertEqual(layers[0, -1, -1, 2:].tolist(), [9, 3])
        payload = ws.encode(t, layers)
        self.assertEqual(len(payload), 80 + 56*19*37)
        header = ws.HEADER.unpack_from(payload)
        self.assertEqual(header[:8], (b"RTSVGS05", 592, 304, 16, 14, 0, 0, 0xabcd))
        self.assertEqual(header[8], ws.checksum(payload[:40], payload[48:]))
        self.assertEqual(payload, ws.encode(t, ws.compile_layers(t)))

    def test_coarse_surroundings_are_visual_only_and_store_absolute_heights(self):
        t = sample_map()
        before = ws.compile_layers(t)
        self.assertFalse(before[11].any())
        self.assertFalse(before[12].any())
        z,x = np.indices(t.height.shape)
        outside = (x*8+z*2+259).astype("f")
        def fn(*args):
            return dict(ws.ecological_fields(*args),hinterland=outside)
        after = ws.compile_layers(t, recipe=fn)
        np.testing.assert_array_equal(before[:11],after[:11])
        packed = ws.unorm_bytes(ws.outer_relief(outside, t.height.shape))
        np.testing.assert_array_equal(after[11], packed)
        h = after[11,...,0].astype(int)+256*after[11,...,1].astype(int)
        np.testing.assert_array_equal(h,outside)
        norm = after[11,...,2:].astype(float)/127.5-1.
        self.assertAlmostEqual(norm[4,5,0],-.1,delta=.005)
        self.assertAlmostEqual(norm[4,5,1],-.025,delta=.005)
        for bad in (outside[:1],-outside,outside*1000,np.full(outside.shape,np.nan)):
            with self.assertRaises(ValueError):
                ws.outer_relief(bad,t.height.shape)

    def test_strip_vertices_follow_world_gradient_on_all_four_sides(self):
        shape = (104,152)
        nz,nx = shape
        step = ws.PITCH
        # The extra half-texel in the mapping puts samples at texel centres.
        def plane(a,b):
            return 3200.+2.*a-b
        z,x = np.indices(shape)
        y = plane(x,z)
        src = ws.terrain_belt.encode(y,shape,step,plane)
        a = ws.unorm_bytes(src)
        sides = a.reshape(4,nz//4,nx,4)
        for i,j,ii,jj in [(0,0,2,0),(0,-1,3,0),(1,0,2,-1),(1,-1,3,-1)]:
            np.testing.assert_array_equal(sides[i,:,j],sides[ii,:,jj])
        u,v = ws.terrain_belt.coordinates(z,x,nz,nx)
        actual = a[:,:,0].astype(int)+256*a[:,:,1].astype(int)
        expect = plane(nx*(.4+.2*u)-.5,nz*(.4+.2*v)-.5)
        np.testing.assert_allclose(actual,expect,atol=.51)
        for side in sides:
            normal = side[:,:,2:].astype(float)/127.5-1.
            np.testing.assert_allclose(normal.mean(axis=(0,1)),[-.025,.0125],atol=.004)
        self.assertEqual(ws.terrain_belt.preview(a,y).shape, shape)
        self.assertIsNone(ws.terrain_belt.preview(a*0,y))
        self.assertFalse(ws.terrain_belt.encode(None,shape,step).any())

    def test_sculpted_belt_joins_coarse_rim_and_never_uses_spare_rows(self):
        shape = (101,96)
        plain = np.full(shape,310.,dtype="f")
        def encode(fn):
            return ws.terrain_belt.encode(plain,shape,ws.PITCH,fn)
        field = ws.unorm_bytes(encode(lambda x,z: 410.+0.*x))
        self.assertFalse(field[-1].any())
        y = (field[:,:,0].astype(int)+256*field[:,:,1].astype(int))[:-1].reshape(4,25,96)
        self.assertTrue((y[:,3]==410).all())
        self.assertTrue((y[:,-1]==310).all())
        self.assertTrue((np.diff(y,axis=1)<=0.).all())
        for fn in (lambda x,z:x[:1],lambda x,z:0*x-1,lambda x,z:z*0+np.nan):
            with self.assertRaises(ValueError):
                encode(fn)

    def test_normals_just_off_the_half_step_match_stacked_bakes(self):
        # Three values from the actual outer terrain, plus both endpoints.
        n = np.asarray([0., 110.5/255., 235.5/255., 223.5/255., 1.], "f")
        packed = ws.unorm_bytes(n)
        self.assertEqual(packed.tolist(), [0,111,235,223,255])
        np.testing.assert_array_equal(ws.unorm_bytes(n.astype("d")), packed)

    def test_no_phantom_water_or_training_apron(self):
        layers = ws.compile_layers(sample_map())
        self.assertFalse(layers[4, :, :, 2].any())
        self.assertFalse(layers[3, :, :, 2:].any())
        self.assertFalse(layers[5, :, :, 1:].any())
        self.assertTrue((layers[2, :, :, 3] == 255).all())
        self.assertTrue((layers[3, :, :, :2] == 255).all())

    def test_water_optics_are_bounded_and_independent_from_wet_cells(self):
        terrain = sample_map()
        before = ws.compile_layers(terrain)
        self.assertEqual(before[6,0,0].tolist(), [45,18,13,0])
        def recipe(*args):
            return dict(ws.ecological_fields(*args), extinction_r=0., mineral=.5, extinction_b=8.)
        after = ws.compile_layers(terrain,recipe=recipe)
        np.testing.assert_array_equal(before[:6],after[:6])
        self.assertEqual(after[6,5,8].tolist(), [0,18,255,128])
        self.assertFalse(terrain.water.any())
        for value in [-1,8.001,np.nan]:
            with self.assertRaisesRegex(ValueError, "extinction_g"):
                ws.compile_layers(terrain,recipe=lambda *args: dict(recipe(*args),extinction_g=value))

    def test_wetness_follows_height_and_distance(self):
        t = sample_map()
        t.water[10, 20] = 275
        t.height[10, 21] = 292
        layers = ws.compile_layers(t)
        self.assertGreater(layers[3, 10, 19, 2], 0)
        self.assertEqual(layers[3, 10, 21, 2], 0)
        self.assertEqual(layers[3, 10, 10, 2], 0)
        self.assertEqual(layers[4, 10, 20, 2], 255)
        self.assertLess(layers[4, 10, 19, 2], 255)

    def test_sun_azimuth_selects_the_correct_side_of_a_ridge(self):
        t = sample_map()
        t.height[:, 18:20] += 90
        layers = ws.compile_layers(t, suns=((.4, math.pi/2), (.4, -math.pi/2)))
        self.assertEqual(layers[3, 8, 15, :2].tolist(), [0, 255])
        self.assertEqual(layers[3, 8, 22, :2].tolist(), [255, 0])

    def test_road_centre_and_dead_end_track_mask(self):
        t = sample_map()
        t.roads = [(64, [(56, 88), (520, 88)])]
        layers = ws.compile_layers(t)
        self.assertEqual(layers[1, 5, 15, 1], 0)
        self.assertLess(layers[1, 5, 15, 0], layers[1, 8, 15, 0])
        self.assertEqual(layers[5, 5, 3, 0], 0)
        self.assertEqual(layers[5, 5, 15, 0], 255)
        self.assertEqual(layers[5, 5, 32, 0], 0)

    def test_scree_moves_downhill_into_a_fan_without_wrapping(self):
        height = np.zeros((15, 11), "f")
        height[:5, :] = np.arange(5, 0, -1)[:, None]*32
        supply = np.zeros_like(height)
        supply[0, 5] = 4.
        fan = ws.scree_deposition(height, supply)
        self.assertAlmostEqual(float(fan.sum()), 4., places=5)
        self.assertGreater(fan[5, 5], fan[0, 5])
        self.assertGreater(fan[5, 3], 0.)
        np.testing.assert_allclose(fan, fan[:, ::-1], atol=1e-6)
        self.assertTrue((fan[6:] == 0.).all())

    def test_flat_basin_keeps_all_the_scree(self):
        height = np.ones((8, 12), "f")
        supply = np.eye(8, 12, dtype="f")
        np.testing.assert_array_equal(ws.scree_deposition(height, supply), supply)

    def test_scree_stops_at_carriageway_and_water(self):
        t = sample_map()
        t.height[:5, :] += np.arange(5, 0, -1)[:, None]*32
        t.water[6, 9] = 273
        t.roads = [(64, [(184, 104), (344, 104)])]
        layers = ws.compile_layers(t)
        self.assertGreater(layers[4, 6, 5, 1], 120)
        self.assertEqual(layers[4, 6, 9, 1], 0)
        self.assertEqual(layers[4, 6, 15, 1], 0)

    def test_meadows_follow_shelter_and_are_stable_across_local_edits(self):
        shape = (140, 172)
        layer = lambda n: np.full(shape, n, dtype="f")
        vacant = layer(0).astype(bool)
        def field(m, v, w):
            return ws.meadow_cover(layer(1), m, layer(.42), v, w)
        normal = field(layer(.2), layer(50), vacant)
        self.assertGreater(float(normal.std()), .15)
        self.assertGreater(float(normal.mean()), .50)
        self.assertLess(float(normal.mean()), .89)
        self.assertLess(np.abs(np.diff(normal,axis=1)).mean(), .13)
        self.assertGreater(field(layer(1),layer(50),vacant).mean(), normal.mean())
        self.assertLess(field(layer(.2),layer(-8),vacant).mean(), .16)
        mask = vacant.copy()
        mask[0,2] = True
        edited = field(layer(.2),layer(50),mask)
        self.assertEqual(edited[0,2], 0.)
        np.testing.assert_array_equal(normal[~mask], edited[~mask])

    def test_junction_distances_follow_a_tangent_arc_and_keep_the_through_axis(self):
        t = sample_map()
        t.roads = [(80, [(0,120), (560,120)]), (64, [(280,120), (280,298)])]
        x, z = t.coordinates()
        j = ws.junctions(t.roads, x, z)
        self.assertTrue(np.all(j[7,12:23,3] == 1.))
        # Collinear centreline survives between the two turnoffs.
        np.testing.assert_allclose(j[7,12:23,0], .5, atol=1e-6)
        np.testing.assert_allclose(j[7:13,17:23,1], j[7:13,17:11:-1,2], atol=1e-6)
        self.assertLess(float(j[8,18,1]), .5)
        self.assertGreater(float(j[8,19,1]), .5)
        np.testing.assert_allclose(j[7,22,1], .5, atol=1e-6)
        np.testing.assert_allclose(j[12,17,1:3], .5, atol=1e-6)
        self.assertFalse(j[:,0,3].any())
        # Reversing the authored roads must not change the surface.
        reverse = [(width, points[::-1]) for width,points in reversed(t.roads)]
        np.testing.assert_allclose(ws.junctions(reverse,x,z), j, atol=1e-6)

    def test_open_roads_and_collinear_extensions_do_not_invent_turns(self):
        x,z = sample_map().coordinates()
        for roads in [[], [(60, [(0,88),(300,88)])],
                      [(60,[(0,88),(200,88)]), (60,[(200,88),(520,88)])],
                      [(60,[(0,88),(440,88)]), (60,[(200,88),(260,88)])]]:
            self.assertFalse(ws.junctions(roads,x,z).any())

    def test_junction_at_world_edge_does_not_wrap(self):
        x,z = sample_map().coordinates()
        j = ws.junctions([(80, [(0,8), (560,8)]), (56, [(8,8), (8,220)])],x,z)
        self.assertEqual(j[0,0,3], 1.)
        self.assertFalse(j[:,-1].any())
        self.assertFalse(j[-1].any())

    def test_t_junction_preserves_the_main_road(self):
        t = sample_map()
        t.roads = [(64, [(56, 88), (520, 88)]), (56, [(248, 104), (248, 248)])]
        self.assertEqual(list(ws.open_road_ends(t.roads)), [(56, 88), (520, 88), (248, 248)])
        layers = ws.compile_layers(t)
        self.assertEqual(layers[5, 5, 15, 0], 255)
        self.assertEqual(layers[5, 15, 15, 0], 0)

    def test_road_join_and_facing_dead_ends(self):
        roads = [(56, [(56, 88), (248, 88)]), (56, [(248, 88), (340, 88)]),
                 (56, [(344, 88), (456, 88)])]
        self.assertEqual(list(ws.open_road_ends(roads)), [(56, 88), (340, 88), (344, 88), (456, 88)])
        self.assertEqual(list(ws.open_road_ends([(32, [(0, 0), (0, 8), (8, 8), (0, 0)])])), [])


if __name__ == "__main__":
    unittest.main()
