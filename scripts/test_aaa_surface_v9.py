"""GPU-free coupons for physical ownership, shading and V9 packaging."""
import tempfile
import unittest
from pathlib import Path

import numpy as np

from aaa_panels import identity
from aaa_panel_check import compare
from aaa_measure import validate_v9
from aaa_recipe import FINISHES
from aaa_sources import preflight
from aaa_surface_v9 import condition_blocks, edges, runoff, relief_normal, stencil
from aaa_uv import raster


class BespokeTests(unittest.TestCase):
    def test_decoded_panel_duplicates_and_transformations(self):
        rng = np.random.default_rng(42)
        mask = np.ones((64,64), dtype=bool)
        mask[:5] = False
        fields = rng.normal(size=(2,64,64))
        pair = {"port": (fields,mask), "starboard": (rng.normal(size=fields.shape),mask)}
        self.assertTrue(compare(pair)["passed"])
        for reflect, turns in ((False,0), (False,1), (True,3)):
            def transform(a):
                return np.roll(np.rot90(a[:,::-1] if reflect else a,turns),2,axis=1)
            pair["starboard"] = ([transform(f) for f in fields],transform(mask))
            audit = compare(pair)
            self.assertFalse(audit["passed"])
            self.assertGreater(audit["worst"]["rough"]["score"],.95)

    def test_readback_rejects_bad_ownership_leaks_or_bc_errors(self):
        audit = dict(layout=dict(shared_texels=0),overlap=0)
        metrics = dict(layout=dict(mirror_charts=0),buried_visible=0,emission_leaks=[0]*6,
                       albedo=dict(over64=0),orm=dict(over64=0))
        validate_v9(metrics,audit)
        for target,key in ((metrics["layout"],"mirror_charts"), (audit["layout"],"shared_texels"),
                           (audit,"overlap"), (metrics,"buried_visible"), (metrics["emission_leaks"],5),
                           (metrics["albedo"],"over64"), (metrics["orm"],"over64")):
            target[key] = 1
            with self.assertRaises(ValueError):
                validate_v9(metrics,audit)
            target[key] = 0

    def test_identity_independent_of_order_and_frame(self):
        names = ["left", "right", "aft"]
        a = {n:identity(n,"hull",61709) for n in names}
        b = {n:identity(n,"hull",61709) for n in reversed(names)}
        self.assertEqual(a,b)
        self.assertEqual(len({tuple(d["crop"]) for d in a.values()}),3)
        self.assertNotEqual(a["left"]["crop"],identity("left","turret",61709)["crop"])

    def test_source_substitution_fails_before_geometry(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root/"07_clean_finish_fields.jpg").write_bytes(b"not the reviewed source")
            with self.assertRaisesRegex(ValueError,"Unreviewed"):
                preflight(root,"eclipse_t1",root)
            self.assertFalse((root/"sources.json").exists())

    def test_convex_concave_and_disconnected(self):
        tri = np.float32([[[0,0,0],[1,0,0],[0,1,0]],[[1,0,0],[0,0,0],[0,0,-1]]])
        n = np.float32([[0,0,1],[0,-1,0]])
        self.assertTrue((edges(tri,n,[1,1])[1][:,2]>.99).all())
        self.assertTrue((edges(tri,-n,[1,1])[1][:,2]<-.99).all())
        self.assertFalse(edges(tri,n,[1,2])[1].any())

    def test_drop_strictly_downhill_and_no_flat_or_air_transfer(self):
        p = np.float32([[0,0,-.12],[0,0,.12],[0,0,0],[.2,0,-.1]])
        n = np.float32([[1,0,0],[1,0,0],[0,0,1],[1,0,0]])
        u,v,gate = runoff(p,n,np.zeros_like(p))
        np.testing.assert_allclose(u,.5)
        self.assertTrue(0<v[0]<1 and v[1]<0)
        np.testing.assert_allclose(gate,[1,1,0,0])

    def test_flat_and_adjacent_height_steps_do_not_make_seams(self):
        a = np.zeros((8,8),dtype="f")
        a[:,4:] = 1
        normal = np.zeros((8,8,3),dtype="f")
        normal[:,:,2] = 1
        self.assertTrue(np.array_equal(relief_normal(a,a,np.ones((8,8,2)),normal.copy()),normal))
        ramp = np.indices(a.shape)[0]*.1
        tilted = relief_normal(ramp,np.ones_like(a),np.ones((8,8,2)),normal.copy())
        self.assertGreater(tilted[4,4,1],0)

    def test_chart_fast_path_and_duplicate_rejection(self):
        uv = np.float32([[[.1,.1],[.5,.1],[.1,.5]],[[.5,.5],[.1,.5],[.5,.1]]])
        np.testing.assert_array_equal(raster(uv,64,hits_only=True),raster(uv,64)[1])
        with self.assertRaisesRegex(ValueError,"Multiple"):
            raster(np.repeat(uv,2,axis=0),64,owners=True)

    def test_bc_cross_channel_filter_preserves_flat_blocks(self):
        a = np.zeros((8,8,3),dtype="u1")
        a[:2,:4,0] = 255
        a[:4,:2,1] = 255
        old = a.copy()
        condition_blocks(dict(orm=a,albedo=old.copy()),np.ones((8,8)))
        self.assertFalse(np.array_equal(a,old))
        np.testing.assert_array_equal(a[4:],old[4:])

    def test_all_serial_paths_are_asymmetric(self):
        for recipe in FINISHES.values():
            a = stencil(recipe.serial)
            self.assertGreater(a.max(),.95)
            self.assertFalse(np.array_equal(a,a[:,::-1]))
