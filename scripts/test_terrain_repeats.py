"""Camera, integrity and texture periodicity regressions. No GPU or game."""
import unittest

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

if __package__:
    from . import terrain_repeats as tiles
else:
    import terrain_repeats as tiles


def pack(n=14):
    ws = tiles.survey
    magic = {14: b"RTSVGS05", 16: b"RTSVGS06", 18: b"RTSVGS07", 22: b"RTSVGS08", 23: b"RTSVGS09", 24: b"RTSVGS10"}[n]
    header = ws.HEADER.pack(magic, 288, 240, ws.PITCH, n, 0, 0, 1, 0, *(0.,)*8)
    body = bytes(n*(288//ws.PITCH)*(240//ws.PITCH)*4)
    checksum = ws.checksum(header[:40], header[48:], body)
    return header[:40] + checksum.to_bytes(8, "little") + header[48:] + body


class RepeatTests(unittest.TestCase):
    def test_striped_cliffs_are_detected_without_a_horizontal_surface(self):
        y, x = np.indices((180, 95))
        # Two faces are out of phase. A row mean would hide the defect.
        a = (110 + 28*np.cos(y*2*np.pi/17)*np.where(x < 47, 1, -1)).astype("u1")
        bands = tiles.wall_bands(Image.fromarray(a), (1, 11, 93, 166))
        peak = next(p for p in bands["vertical_shift"]["peaks"] if p["period_px"] == 17)
        self.assertGreater(peak["correlation"], .95)
        self.assertGreater(bands["vertical_shift"]["rms"], 15.)
        self.assertFalse(bands["horizontal_shift"]["peaks"])
        out = tiles.wall_bands(Image.fromarray(a.T), (11, 1, 166, 93))
        self.assertEqual(out["horizontal_shift"], bands["vertical_shift"])

    def test_texture_axes_use_the_line_direction_with_no_periodic_edges(self):
        y, x = np.indices((96, 101))
        for value, angle in ((x, 90.), (y, 0.), (x-y, 45.), (x+y, 135.)):
            rows = tiles.texture_axes(7*value + 1.)
            self.assertEqual(len(rows), 3)
            for row in rows:
                self.assertEqual(row["coherence"], 1.)
                self.assertEqual(row["axis_degrees"], angle)
            dim = tiles.texture_axes(-value*.3)
            self.assertEqual([r["axis_degrees"] for r in dim], [angle]*3)
            self.assertGreater(rows[0]["contrast"], dim[0]["contrast"])
        a = np.full((52, 72), 177, dtype="u1")
        self.assertTrue(all(r["axis_degrees"] is None and r["contrast"] == 0.
                            for r in tiles.wall_bands(Image.fromarray(a), (0, 0, 72, 52))["texture_axes"]))
        a[:, :3] -= 50
        out = tiles.wall_bands(Image.fromarray(a), (3, 0, 72, 52))
        self.assertEqual(out["texture_axes"][0]["coherence"], 0.)

    def test_texture_axes_reject_incomplete_kernels_and_invalid_radiance(self):
        for a, steps in ((np.zeros((16, 16)), [8]), (np.zeros((45, 50)), [0]),
                         (np.zeros((52, 40)), [-2]), (np.full((40, 40), np.nan), [1])):
            with self.assertRaises(ValueError):
                tiles.texture_axes(a, steps)
        y, x = np.indices((97, 97))
        rows = tiles.texture_axes((x-48.)**2 + (y-48.)**2)
        for row in rows:
            self.assertEqual(row["coherence"], 0.)
            self.assertIsNone(row["axis_degrees"])
            self.assertGreater(row["contrast"], 0.)

    def test_wall_bands_are_linear_not_periodic_at_crop_boundary(self):
        a = np.zeros((121, 57))
        a[[0, -1]] = 210.
        result = tiles.band_profile(a)
        self.assertTrue(all(k["period_px"] < 10 for k in result["peaks"]))
        self.assertEqual(tiles.band_profile(a+17), result)
        self.assertEqual(tiles.band_profile(a*0), {"rms": 0., "peaks": []})
        image = Image.new("RGB", (1920, 1080))
        for rect in [(0, 0, 93, 31), (-1, 44, 52, 94), (30, 0, 1130, 560), (2, 0, 138, 1081)]:
            with self.assertRaises(ValueError):
                tiles.wall_bands(image, rect)

    def test_only_the_recorded_frame_and_pack_are_accepted(self):
        import json
        from tempfile import TemporaryDirectory
        from pathlib import Path
        with TemporaryDirectory() as folder:
            p = Path(folder)/"hero.png"
            cam = [1, 2, 3, 5, 6, 7, 0, 60]
            with self.assertRaises(ValueError):
                tiles.checked_camera(p, "survey", "png")
            self.assertEqual(tiles.checked_camera(p, "survey", "png", cam), cam)
            p.with_suffix(".view.json").write_text(json.dumps(
                dict(camera=cam, survey_sha256="survey", image_sha256="png")))
            self.assertEqual(tiles.checked_camera(p, "survey", "png"), cam)
            for s, img, pose in (("bad", "png", cam), ("survey", "bad", None),
                                 ("survey", "png", [*cam[:-1], 70])):
                with self.assertRaises(ValueError):
                    tiles.checked_camera(p, s, img, pose)

    def test_survey_lengths_counts_and_digest(self):
        for count in (14, 16, 18, 22, 23, 24):
            raw = pack(count)
            self.assertEqual(tiles.unpack(raw).shape, (count, 15, 18, 4))
            for bad in (b"", raw[:-1], raw + bytes(8), raw[:-1]+b"!", b"RTSVGS04"+raw[8:]):
                with self.assertRaises(ValueError):
                    tiles.unpack(bad)

    def test_equal_edge_spans_distinguish_a_step_from_a_gradient(self):
        flat = np.broadcast_to(np.arange(6)[:, None]*3., (6, 40)).copy()
        self.assertEqual(tiles.edge_metrics(flat)["residual"], 0.)
        flat[3:] += 12.
        flat[1:, 0:4] += 90.
        result = tiles.edge_metrics(flat)
        self.assertEqual(result["residual"], 12.)
        self.assertEqual(result["signed_jump"], 15.)
        self.assertEqual(result["abs_flank"], 3.)
        with self.assertRaises(ValueError):
            tiles.edge_metrics(flat[:, :14])
        flat[2, 15] = np.nan
        with self.assertRaises(ValueError):
            tiles.edge_metrics(flat)

    def test_four_edges_keep_outside_to_inside_sign_and_strip_identity(self):
        layers = np.zeros((16, 64, 80, 4), dtype="u1")
        layers[0, :, :, 3] = 2
        for pos, side in enumerate(("z0", "z1", "x0", "x1")):
            layers[13, pos*16:(pos+1)*16, :, 0] = 20+pos
            x, y, z = tiles.edge_samples(layers, side, 200, 400, 4)
            self.assertEqual(x.shape, (6, 50))
            np.testing.assert_allclose(y[0:3], 20+pos)
            np.testing.assert_allclose(y[3:], 512.)
            dist = x if side.startswith("x") else z
            self.assertEqual(dist[3, 0]-dist[2, 0], 20. if side.endswith("0") else -20.)
        for args in [("bad", 200, 400, 4), ("z0", 10, 22, 4), ("x0", 0, 1050, 4)]:
            with self.assertRaises(ValueError):
                tiles.edge_samples(layers, *args)

    def test_edge_camera_measures_sdr_jump_and_rejects_plan_and_hidden_edges(self):
        layers = np.zeros((16, 64, 64, 4), dtype="u1")
        im = np.full((300, 240), 82, dtype="u1")
        im[150:] = 126
        camera = (500., 300., 200., 500., 0., 0., 0., 70.)
        args = (Image.fromarray(im), layers)
        stats = tiles.edge_profile(*args, camera, "z0", 444, 560)
        self.assertEqual(stats["signed_jump"], 44.)
        self.assertEqual(stats["abs_flank"], 0.)
        self.assertEqual(stats["transects"], 29)
        for alternate in [(*camera[:6], 500, 60), (500., 0., 400., *camera[3:])]:
            with self.assertRaises(ValueError):
                tiles.edge_profile(*args, alternate, "z0", 444, 560)

    def test_perspective_and_orthographic(self):
        camera = (0, 0, 40, 0, 0, 0, 0, 90)
        size = (101, 51)
        self.assertEqual(tiles.projection(camera, size, 0, 0, 0), (25., 50.))
        x = np.array([4., 4.])
        z = np.array([0., 20.])
        row, col = tiles.projection(camera, size, x, 2., z)
        np.testing.assert_allclose(row, [25-1.275, 25-2.55])
        np.testing.assert_allclose(col, [50+2.55, 50+5.1])
        row, col = tiles.projection((*camera[:6], 51, 60), size, x, 2., z)
        np.testing.assert_allclose(row, [23, 23])
        np.testing.assert_allclose(col, [54, 54])
        with self.assertRaises(ValueError):
            tiles.projection(camera, size, x, 2., 40.)
        with self.assertRaises(ValueError):
            tiles.projection(camera, size, 300., 2., z)
        with self.assertRaises(ValueError):
            tiles.projection((0, 1, 0, 0, 0, 0, 100, 40), size, 0, 0, 0)

    def test_expected_distance_at_two_sampling_rates(self):
        rng = np.random.default_rng(42)
        tex = np.tile(rng.normal(size=(310, 22)), (1, 17))
        for step in (1, 2):
            sample = tex[::step, ::step]
            result = tiles.repeat(sample, step, 10)
            across, along = result["axes"][22]
            self.assertGreater(across, .99)
            self.assertLess(abs(along), .07)
            self.assertLess(abs(result["axes"][40][0]), .07)
        self.assertEqual(tiles.repeat(np.full((95, 92), 15.), 1, 8)["peaks"], [])
        with self.assertRaises(ValueError):
            tiles.repeat(tex[:13], 2, 10)

    def test_shingle_repeat_survives_a_rotation_and_ignores_short_rectangles(self):
        field = np.random.default_rng(38).normal(size=(168, 160))
        # Copy a noise tile obliquely without toroidal wrap. The axes
        # stay quiet, but the 12/16 displacement is exactly two metres.
        field[16:,12:] += field[:-16,:-12].copy()
        result = tiles.repeat(field, 1, 5)
        self.assertEqual(result["shingle"][20][:2], [12,16])
        self.assertGreater(result["shingle"][20][2], .40)
        self.assertLess(max(map(abs, result["axes"][20])), .07)
        self.assertNotIn(33, tiles.repeat(field[:91], 1, 5)["shingle"])
        self.assertEqual(tiles.repeat(field, 1, 32)["shingle"], {})
        self.assertEqual(tiles.repeat(field*0, 1, 5)["shingle"], {})

    def test_no_wrap_even_in_asymmetric_patch(self):
        x = np.random.default_rng(2).normal(size=(90, 101))
        x[:, :22] *= 90
        x[:, -22:] = x[:, :22]
        r = tiles.repeat(x, 1, 8)
        f = x - gaussian_filter(x, 8)
        a, b = f[:, :-22], f[:, 22:]
        exact = np.sum(a*b)/np.sqrt(np.sum(a*a)*np.sum(b*b))
        self.assertAlmostEqual(r["axes"][22][0], exact, delta=0.00006)

    def test_empty_patch_and_clipping(self):
        data = tiles.unpack(pack())
        camera = (144, 192, 312, 144, 0, 120, 480, 40)
        with Image.new("RGB", (192, 108), "white") as image:
            r = tiles.analyze(image, data, camera, (16, 16, 232, 224))
            self.assertEqual(r["brightness"]["fine"]["peaks"], [])
            self.assertEqual(r["brightness"]["micro"]["rms"], 0.)
            self.assertEqual(r["brightness"]["micro"]["shingle"], {})
            with self.assertRaises(ValueError):
                tiles.analyze(image, data, camera, (16, 16, 292, 224))
