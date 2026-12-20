"""Headless numerical and byte-contract regressions for terrain_relief_v6."""
import hashlib
import json
from pathlib import Path
import runpy
import tempfile
import unittest

import numpy as np
from PIL import Image

if __package__:
    from . import terrain_relief_v6 as t
    from .asset_studio_terrain import height_at
else:
    import terrain_relief_v6 as t
    from asset_studio_terrain import height_at


def analytic(rows=256, cols=256, periodic=False):
    y, x = np.indices((rows, cols)) + .5
    k = (2 if periodic else 1)*np.pi
    a, b = 4*k/cols, (6 if periodic else 5)*k/rows
    f = 48*np.pi/cols
    h = .5 + .23*np.cos(a*x) + .12*np.cos(b*y) + .02*np.cos(f*x)
    p = -.23*a*np.sin(a*x) - .02*f*np.sin(f*x)
    q = -.12*b*np.sin(b*y)
    return h, p, q


def normal(p, q):
    v = np.stack((-p, -q, np.ones_like(p)), -1)
    return .5 + .5*v/np.linalg.norm(v, axis=-1, keepdims=True)


class Water(unittest.TestCase):
    def test_exact_half_open_pond(self):
        y = np.full((9, 13), 12, dtype=np.uint16)
        y[2:7, 3:10] = 9
        y[3:6, 4:8] = 6
        wet = y < 10
        blocks = t.export_water_blocks(y, wet, 10)
        self.assertEqual(len(blocks), 5)
        depth = np.zeros_like(y)
        for block in blocks:
            x, bottom, z = block["min"]
            right, top, end = block["max"]
            self.assertEqual((block["material"], top), (11, 10))
            self.assertTrue(x < right and z < end and bottom < top)
            self.assertFalse(depth[z:end, x:right].any())
            depth[z:end, x:right] = top-bottom
        np.testing.assert_array_equal(depth, np.maximum(0, 10-y.astype(int)))
        self.assertEqual(depth.sum(), 71)
        with self.assertRaisesRegex(ValueError, "5 blocks"):
            t.export_water_blocks(y, wet, 10, max_blocks=4)
        with self.assertRaisesRegex(ValueError, "71 cells exceeds budget 70"):
            t.export_water_blocks(y, wet, 10, max_budget=70)

    def test_stock_budget_is_inclusive_and_cannot_be_raised(self):
        y = np.full((258, 258), 10, dtype=np.int16)
        y[1:-1, 1:-1] = 6
        self.assertEqual(t.export_water_blocks(y, y < 10, 10),
                         [dict(min=[1, 6, 1], max=[257, 10, 257], material=11)])
        y[20, 20] -= 1
        for limit in (262144, 999999):
            with self.assertRaisesRegex(ValueError, "262145 cells exceeds budget 262144"):
                t.export_water_blocks(y, y < 10, 10, max_budget=limit)

    def test_spills_frame_and_mask_holes(self):
        y = np.full((8, 8), 15)
        y[1:5, 1:5] = 11
        wet = y < 12
        wet[3, 3] = False
        with self.assertRaisesRegex(ValueError, "spill"):
            t.export_water_blocks(y, wet, 12)
        y[0, 2] = 11
        with self.assertRaisesRegex(ValueError, "boundary"):
            t.export_water_blocks(y, y < 12, 12)
        with self.assertRaisesRegex(ValueError, "dry"):
            t.export_water_blocks(y, y > 12, 12)
        self.assertEqual(t.export_water_blocks(y, y < 1, 12), [])

    def test_world_interpolation_and_recipe(self):
        y = np.full((32, 32), 90, dtype=np.uint16)
        y[13:17, 12:19] = 80
        world = t.water_ground(y, 16)
        flat = y.ravel().tolist()
        for z in range(199, 222):
            for x in range(182, 207):
                self.assertEqual(world[z, x], height_at(flat, 32, 16, x, z))
        with tempfile.TemporaryDirectory() as tmp:
            manifest = t.export_asset_studio_v2((y-80)/10, np.zeros_like(y), tmp, samples=32,
                cell=16, ground=80, ceiling=128, hmin_cells=80, hmax_cells=90,
                water_mask=world < 84, water_level_cells=84)
            recipe = json.loads((Path(tmp)/"recipe.json").read_bytes())
            self.assertEqual({b["material"] for b in recipe["blocks"]}, {"water"})
            volume = np.maximum(0, 84-world.astype(int)).sum()
            self.assertEqual(manifest["stats"]["water"]["cells"], volume)
            studio = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))
            layout = dict(assets=[dict(id="probe", type="stock", kind="Tank", at=[248, 248])])
            ron = studio["compile_baked_map"](recipe, Path(tmp), layout=layout)
            self.assertEqual(ron.count("material:11)"), len(recipe["blocks"]))
            self.assertIn("at:(248,80,248)", ron)  # water at 84 cannot support a tank
            self.assertNotIn("water", studio["SOLIDS"])
            self.assertNotIn("water", studio["SURFACES"])


class Relief(unittest.TestCase):
    def test_fft(self):
        for mode in ("mirror", "periodic"):
            for shape in ((256, 256), (121, 157)):
                h, p, q = analytic(*shape, periodic=mode == "periodic")
                z = t.integrate_gradients_fft(p, q, mode)
                rmse = np.sqrt(np.mean((z - h + h.mean())**2))
                print(f"{mode} {shape} RMSE={rmse:.12g}")
                self.assertLess(rmse, 1e-6)
        with self.assertRaises(ValueError):
            t.integrate_gradients_fft(p, q, "open")

    def test_dequantisation(self):
        ramp = np.tile(np.arange(128)/8, (32, 1))
        codes = np.rint(ramp).astype("u1")
        h = t.dequantise_projected(codes)
        self.assertLessEqual(np.abs(h-codes).max(), .5)
        self.assertLess(np.std(h-ramp), np.std(codes-ramp))

    def test_transfer_and_fusion(self):
        h, p, q = analytic()
        mapped, metrics = t.calibrate_transfer_monotone(h**2, p, q)
        self.assertEqual(metrics["bands"], 48)
        self.assertEqual(metrics["positive_bands"], 1.)
        self.assertTrue((np.diff(metrics["values"]) > 0).all())
        self.assertGreater(np.corrcoef(mapped.ravel(), h.ravel())[0, 1], .998)
        for sx, sy in ((1, 1), (-1, 1), (1, -1)):
            fused, info = t.fuse_depth_and_normals(h, normal(sx*p, sy*q), sigma=3)
            self.assertFalse(info["fallback"])
            self.assertEqual((info["sign_x"], info["sign_y"]), (sx, sy))
            self.assertEqual(info["positive_bands"], 1.)
            self.assertGreater(info["mid_band_corr"], .99)
            self.assertLess(np.std(fused-h), .005)
        print(f"positive_bands={info['positive_bands']} mid_band_corr={info['mid_band_corr']:.12f}")

    def test_fallback(self):
        h, p, q = analytic()
        _, metrics = t.calibrate_transfer_monotone(h, -p, -q)
        self.assertEqual(metrics["positive_bands"], 0.)
        noise = np.random.default_rng(42).standard_normal((2, *p.shape))
        for d, rgb in ((h, normal(-p, -q)), (h, 1-normal(p, q)),
                       (h, normal(p*0, q*0)), (h*0, normal(p, q)), (h, normal(*noise))):
            out, info = t.fuse_depth_and_normals(d, rgb, sigma=3)
            self.assertTrue(info["fallback"])
            np.testing.assert_array_equal(out, d)

    def test_protection_and_mismatch(self):
        a = np.zeros((64, 64))
        mask = a.astype(bool)
        mask[20:40, 30:35] = True
        b = a + 1
        b[:10] = 10
        out = t.local_trust_blend(a, b, mask)
        self.assertTrue((out[19:41, 29:36] == 0).all())
        self.assertEqual(out[0, 0], 0)
        self.assertEqual(out[-1, -1], 1)
        self.assertTrue(0 < out[30, 36] < 1)

    def test_exact_flow(self):
        def field(epsilon):
            a = np.ones((5, 5))
            a.flat[6:10] = [.5 + k*epsilon for k in (5, 4, 3)] + [.4]
            return t.flow_accumulation(a)
        np.testing.assert_array_equal(field(1e-6), field(1e-3))
        self.assertEqual(field(1e-6).flat[9], 7)
        a = np.ones((3, 3))
        a[1, 0] = a[1, 2] = 0
        self.assertEqual(t.flow_accumulation(a)[1, 0], 2)

    def test_erosion(self):
        h = analytic(64, 64)[0]
        before = h.copy()
        delta, masks, stats = t.erode_offline_delta(h, .18, droplets=700)
        other, repeat, diag = t.erode_offline_delta(h, .18, droplets=700)
        self.assertEqual(diag, stats)
        self.assertEqual(stats["total_mass_delta"], delta.sum())
        self.assertAlmostEqual(stats["deposited"]-stats["removed"], delta.sum(), places=10)
        np.testing.assert_array_equal(h, before)
        np.testing.assert_array_equal(other, delta)
        self.assertFalse(np.array_equal(delta, t.erode_offline_delta(h, .18, 3, 700)[0]))
        self.assertEqual(set(masks), set(t.MASKS))
        for name, a in masks.items():
            np.testing.assert_array_equal(a, repeat[name])
            self.assertTrue(0 <= a.min() < a.max() <= 1)
        thermal = t.erode_offline_delta(h, 1, droplets=0)[0]
        self.assertGreater(np.abs(thermal).max(), 0)
        self.assertAlmostEqual(thermal.sum(), 0)
        off = t.erode_offline_delta(h, .18, droplets=0, thermal_iters=0)
        self.assertFalse(off[0].any())


class Export(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        self.args = dict(samples=32, cell=16, ground=96, ceiling=4096,
                         hmin_cells=1, hmax_cells=4095)
        self.h = np.linspace(0, 1, 32**2).reshape(32, 32)
        self.m = np.resize(np.array(list(t.DRY), "u1"), self.h.shape)

    def export(self, **kw):
        return t.export_asset_studio_v2(self.h, self.m, self.out, **(self.args | kw))

    def test_contract(self):
        masks = {k: self.h for k in t.MASKS}
        def run():
            manifest = self.export(visual_masks=masks)
            hashes = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in self.out.iterdir()}
            self.assertEqual(manifest["outputs_sha256"], {k: v for k, v in hashes.items()
                                                         if k != "manifest.json"})
            return hashes
        self.assertEqual(run(), run())
        recipe = json.loads((self.out/"recipe.json").read_bytes())
        self.assertEqual(recipe["version"], 2)
        r16 = (self.out/"elevation.r16").read_bytes()
        ids = (self.out/"material-ids.u8").read_bytes()
        self.assertEqual(len(r16), 2048)
        self.assertEqual(len(ids), 1024)
        self.assertEqual(ids, self.m.tobytes())
        expected = [1 + (int(u*65535+.5)*4094+32767)//65535 for u in self.h.flat]
        np.testing.assert_array_equal(np.frombuffer(r16, "<u2"), expected)
        with np.load(self.out/"visual-masks.npz") as masks:
            np.testing.assert_allclose(masks["flow"], self.h, atol=1e-7)

    def test_invalid(self):
        for key, value in (("cell", 2), ("ground", 81), ("subsoil", "water"),
                           ("focus", [0, 42]), ("ceiling", 4097), ("samples", 1415)):
            with self.assertRaises(ValueError):
                self.export(**{key: value})
        self.m = self.m.astype(int)
        for bad in (11, 99, 262, -250):
            self.m[0, 0] = bad
            with self.assertRaises(ValueError):
                self.export()
        self.assertFalse(list(self.out.iterdir()))

    def test_saturation(self):
        stats = self.export(hmin_cells=-100, hmax_cells=4200)["stats"]
        self.assertEqual((stats["min_cells"], stats["max_cells"]), (1, 4095))
        self.assertTrue(stats["ceiling_clip"] > 0 and stats["floor_clip"] > 0)
        for idx in (0, -1):
            protected = np.zeros_like(self.h)
            protected.flat[idx] = 1
            with self.assertRaisesRegex(ValueError, "protected"):
                self.export(hmin_cells=-100, hmax_cells=4200, protected_mask=protected)

    def test_resampling(self):
        self.h = np.indices((64, 64)).sum(axis=0) % 2
        self.m = np.where(self.h, 6, 8)
        self.export()
        z = np.fromfile(self.out/"elevation.r16", "<u2").reshape(32, 32)
        self.assertLess(np.abs(z[2:-2, 2:-2].astype(float) - 2048).max(), 2)
        self.assertEqual(set((self.out/"material-ids.u8").read_bytes()), {8})

    def test_registered_images_and_guard(self):
        codes = np.rint(self.h*255).astype("u1")
        mask = np.zeros_like(codes)
        mask[10:20, :] = 255
        Image.fromarray(codes).save(self.out/"depth.png")
        Image.fromarray(self.m).save(self.out/"layout.png")
        Image.fromarray(mask).save(self.out/"guard.png")
        Image.new("RGB", (32, 32), (128, 128, 255)).save(self.out/"flat.jpg")
        dest = self.out/"result"
        args = ["--depth", self.out/"depth.png", "--layout", self.out/"layout.png",
                "--normal", self.out/"flat.jpg", "--protected", self.out/"guard.png",
                "--samples", 32, "--cell", 16, "--out", dest, "--droplets", 128]
        result = t.main(list(map(str, args)))
        meta = result["parameters"]["meta"]
        self.assertTrue(meta["fusion"]["fallback"])
        self.assertEqual(meta["protected_changed"], 0)
        cells = np.fromfile(dest/"elevation.r16", "<u2").reshape(32, 32)
        expected = t._elevation(codes/255., 170, 944)
        np.testing.assert_array_equal(cells[9:21], expected[9:21])
        self.assertEqual((dest/"material-ids.u8").read_bytes(), self.m.tobytes())
        self.assertEqual(meta["sources_sha256"]["normal"],
                         hashlib.sha256((self.out/"flat.jpg").read_bytes()).hexdigest())

    def test_guard_after_filtering(self):
        self.h = np.ones((64, 64))
        self.m = np.zeros_like(self.h, dtype="u1")
        self.h[10, 10] = .5
        with self.assertRaisesRegex(ValueError, "protected output"):
            self.export(hmax_cells=6000, protected_mask=self.h == .5)


if __name__ == "__main__":
    unittest.main(verbosity=2)
