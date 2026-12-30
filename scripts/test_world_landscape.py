"""Small rectangular CPU samples. No native sampler, source maps or GPU required."""
from pathlib import Path
import struct
import unittest
from unittest.mock import patch

import numpy as np

if __package__:
    from . import check_range_mountains, world_build as build, world_survey as ws
    from .world_recipes import landscape
else:
    import check_range_mountains
    import world_build as build
    import world_survey as ws
    from world_recipes import landscape


def field(rows=48, cols=39):
    z, x = np.indices((rows, cols), dtype="f")
    h = 86.+np.clip((x-18.)*23., 0., 138.)
    mat = np.where(x >= 18, 6, 7).astype("u2")
    water = np.zeros_like(mat)
    water[8:12, 5:10] = 90
    flags = np.zeros_like(mat)
    flags[2:7, 2:7] = 1
    flags[14:16] = 2
    return ws.Terrain(0x1256, h, mat, water, flags, [(32, [(0, 240), (16*cols, 240)])])


def choose(t, mode="landscape", **kwargs):
    return build.select_recipe(Path("unused.ron"), t, mode, None, **kwargs)


def bake(t, options):
    return ws.compile_layers(t, recipe=options["recipe"], suns=options["suns"])


class Landscape(unittest.TestCase):
    def test_explicit_profile_never_samples_a_source_or_registers_an_atlas(self):
        t = field()
        with patch.object(ws, "sample", side_effect=AssertionError), patch.object(Path, "read_bytes", side_effect=AssertionError):
            recipe = choose(t)
            self.assertEqual(recipe["apron"], ws.NO_APRON)
            self.assertEqual(recipe["suns"], landscape.RANGE_SUNS)
            self.assertEqual(choose(t, lighting="stock")["suns"], ws.SUNS)
            self.assertTrue(all(p.suffix == ".py" for p in recipe["inputs"]))
            self.assertEqual(choose(t, "generic")["recipe"], ws.ecological_fields)
            with self.assertRaises(ValueError):
                choose(t, "generic", lighting="range")
            with self.assertRaises(ValueError):
                choose(t, lighting="missing")
            x, z = t.coordinates()
            fields = recipe["recipe"](t, x, z, ws.roads(t, x, z)[0])
        self.assertGreater(fields["litter"][4, 4], fields["litter"][-1, -1])
        self.assertTrue(fields["floodplain"][t.water > 0].max() == 0.)
        self.assertTrue(fields["floodplain"][t.flags == 2].max() == 0.)
        self.assertTrue(fields["caprock"][:, 20].max() > .4)
        self.assertTrue(fields["mineral"][10, 7] > fields["mineral"][-1, -1])

    def test_small_field_keeps_registered_v5_and_has_no_phantom_water(self):
        t = field(16, 24)
        t.water.fill(0)
        before = build.physical_digest(t)
        options = choose(t)
        layers = bake(t, options)
        self.assertEqual(len(layers), len(ws.LAYERS))
        self.assertFalse(layers[3, ..., 2].any())
        self.assertFalse(layers[6, ..., 3].any())
        self.assertFalse(layers[2, t.flags == 2, 0].any())
        self.assertEqual(build.physical_digest(t), before)
        generic = bake(t, choose(t, "generic"))
        np.testing.assert_array_equal(generic, ws.compile_layers(t))
        self.assertNotEqual(build.cache_inputs(t, options, {}), build.cache_inputs(t, choose(t, "generic"), {}))

    def test_scatter_banks_and_real_height_survive_the_whole_v10_pipeline(self):
        t = field()
        before = build.physical_digest(t)
        options = choose(t)
        layers = bake(t, options)
        self.assertEqual(layers.shape, (24, *t.height.shape, 4))
        self.assertFalse(layers[2, t.water > 0, 0].any())
        self.assertTrue(layers[23, ..., 0].any())
        self.assertTrue(layers[22, ..., 0].any())
        np.testing.assert_array_equal(layers[0, ..., 2].astype("u2")+256*layers[0, ..., 3].astype("u2"), t.height)
        ws.terrain_horizon.audit_seams(layers)
        raw = ws.encode(t, layers, options["suns"], options["apron"])
        self.assertEqual(raw[:8], b"RTSVGS10")
        self.assertEqual(struct.unpack_from("<Q", raw, 32)[0], t.key)
        self.assertEqual(struct.unpack_from("<Q", raw, 40)[0], ws.checksum(raw[:40], raw[48:]))
        self.assertEqual(build.physical_digest(t), before)
        t.height[0, 0] += 1
        self.assertNotEqual(build.physical_digest(t), before)

    def test_alpine_replaces_only_the_outer_relief_and_light_receivers(self):
        t = field()
        old = choose(t)
        new = choose(t,"alpine")
        self.assertNotEqual(old["recipe"].__name__,new["recipe"].__name__)
        self.assertTrue(any(path.name=="range_orogeny.py" for path in new["inputs"]))
        self.assertEqual(new["suns"],old["suns"])
        original = build.physical_digest(t)
        previous, candidate = bake(t,old), bake(t,new)
        for k in (0,5,6,7,12,13):
            np.testing.assert_array_equal(previous[k],candidate[k])
        self.assertGreater(np.count_nonzero(previous[11]!=candidate[11]),500)
        self.assertEqual(build.physical_digest(t),original)
        ws.terrain_horizon.audit_seams(candidate)
        packed = ws.encode(t,candidate,new["suns"],new["apron"])
        self.assertEqual(struct.unpack_from("<Q",packed,32)[0],t.key)
        self.assertEqual(struct.unpack_from("<Q",packed,40)[0],ws.checksum(packed[:40],packed[48:]))
        baseline = ws.encode(t,previous,old["suns"],old["apron"])
        # Repeat after switching profiles. A prior bake must not change
        # the next one through the noise sequence or shared survey arrays.
        self.assertEqual(ws.encode(t,bake(t,old),old["suns"],old["apron"]),baseline)
        self.assertEqual(ws.encode(t,bake(t,new),new["suns"],new["apron"]),packed)
        report = check_range_mountains.compare(baseline,packed)
        self.assertGreater(report["outer_changed"],100)
        with self.assertRaisesRegex(ValueError,"No change"):
            check_range_mountains.compare(baseline,baseline)
        damaged = candidate.copy()
        damaged[0,5,5,2] ^= 1
        with self.assertRaisesRegex(ValueError,"layer 0"):
            check_range_mountains.compare(baseline,ws.encode(t,damaged,new["suns"],new["apron"]))
        short = field(16,24)
        np.testing.assert_array_equal(bake(short,choose(short)),bake(short,choose(short,"alpine")))

    def test_custom_map_has_room_for_real_orogeny_beyond_the_protected_rim(self):
        # The 48-row V10 fixture exercises the alpine base and snow, but
        # the protected margins meet before uplift can form spurs there.
        # Check just the outside height chart on a 4096 dm plain.
        height = np.full((256,256),80.,dtype="f")
        actual,_ = landscape._backdrop(height,80.,alpine=True)
        with patch.object(landscape.range_orogeny,"uplift",return_value=np.zeros_like(height)):
            base,_ = landscape._backdrop(height,80.,alpine=True)
        delta = abs(actual-base)
        self.assertGreater(np.count_nonzero(delta > 10.),1000)
        self.assertGreater(delta.max(),100.)
        z,x = (np.indices(height.shape,dtype="f")-127.5)*5*ws.PITCH
        protected = np.maximum(abs(x),abs(z)) <= 2048.+2700.
        np.testing.assert_array_equal(actual[protected],base[protected])
        self.assertTrue((height == 80.).all())

    def test_exterior_continues_current_samples_and_shares_half_step_heights(self):
        h = field().height
        low, detail = landscape._backdrop(h, 86.)
        z, x = np.indices(h.shape, dtype="f")
        np.testing.assert_array_equal(low, detail(x, z))
        tiles = ws.terrain_crags.encode(low, detail, ws.PITCH, ws.terrain_belt.rings(len(h)))
        decoded = ws.terrain_crags.decode(tiles, low)
        np.testing.assert_array_equal(decoded[::2, ::2], np.rint(low))
        # First centre on the south boundary in outer-atlas coordinates.
        a = np.array([[(5.5+2*h.shape[1])/5.-.5]], dtype="f")
        b = np.array([[(.5+2*h.shape[0])/5.-.5]], dtype="f")
        self.assertAlmostEqual(float(detail(a, b)[0, 0]), float(h[0, 5]), places=3)


if __name__ == "__main__":
    unittest.main()
