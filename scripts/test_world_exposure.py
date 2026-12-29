"""Synthetic display values and capture provenance. No game or reference images."""
from contextlib import redirect_stdout
from hashlib import sha256
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest

import numpy as np
from PIL import Image, PngImagePlugin

if __package__:
    from . import world_exposure as exposure
else:
    import world_exposure as exposure


class MetricsTests(unittest.TestCase):
    def test_window_uses_full_height_and_rounds_up_from_even(self):
        self.assertEqual(exposure.geometry(1600, 900), ((368, 144, 1536, 531), 105))
        for height, side in ((24, 3), (450, 53), (720, 85), (1080, 127), (2160, 253)):
            self.assertEqual(exposure.geometry(720, height)[1], side)

    def test_reflection_repeats_edges_on_both_axes(self):
        line = np.array([0, 3, 12], np.float32)
        values = line + line[:, None]
        expected = [[2, 6, 10], [6, 10, 14], [10, 14, 18]]
        np.testing.assert_array_equal(exposure.box_mean(values, 3), expected)
        np.testing.assert_array_equal(exposure.box_mean(values, 1), values)

    def test_luma_uses_display_rgb_and_raw_percentiles(self):
        rgb = np.full((24, 4, 3), [120, 75, 13], np.uint8)
        stats = exposure.measure(rgb)["roi"]
        self.assertAlmostEqual(stats["p05"], 120*.2126 + 75*.7152 + 13*.0722, places=4)
        rgb[:, :2] = 0
        rgb[:, 2:] = 255
        full = exposure.measure(rgb)["full"]
        self.assertAlmostEqual(full["p05"], 0.)
        self.assertAlmostEqual(full["p95"], 255., places=4)
        self.assertAlmostEqual(full["span"], 255., places=4)
        self.assertAlmostEqual(full["sigma"], np.std([0, 85, 170, 255]), places=4)

    def test_no_hud_bleed_into_region(self):
        rgb = np.full((300, 500, 3), 255, np.uint8)
        rgb[48:177, 115:480] = 0
        stats = exposure.measure(rgb)
        self.assertEqual(stats["roi"], dict(p05=0., p95=0., span=0., sigma=0.))
        self.assertGreater(stats["full"]["sigma"], 0.)


class PairTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.a, self.b = [Path(root.name)/side for side in ("before", "after")]
        self.pose = [5, 25, 45, 70, 5, 115, 0, 40]
        for folder, level in ((self.a, 10), (self.b, 40)):
            folder.mkdir()
            Image.new("RGB", (40, 24), (level,)*3).save(folder/"front.png")

    def stamp(self, folder):
        return sha256((folder/"front.png").read_bytes()).hexdigest()

    def record(self, folder, **changes):
        row = dict(scene="1"*64, exe="2"*64, survey="3"*64, aa="spatial",
                   views=dict(front=self.pose), zone=1, look="golden",
                   size="40,24", sha256=dict(front=self.stamp(folder)))
        row.update(changes)
        (folder/"meta.json").write_text(json.dumps(row), encoding="utf8")

    def test_cli_and_explicit_subset(self):
        Image.new("RGB", (40, 24)).save(self.a/"other.png")
        with self.assertRaisesRegex(ValueError, "Unpaired"):
            exposure.compare(self.a, self.b)
        output = StringIO()
        with redirect_stdout(output):
            exposure.main([str(self.a), str(self.b), "--views", "front"])
        item, = json.loads(output.getvalue())["pairs"]
        self.assertEqual(item["camera_check"], "unknown")
        self.assertFalse(item["same_rgb"])
        self.assertAlmostEqual(item["delta"]["roi"]["p95"], 30., places=4)

    def test_file_and_frame_identity_are_distinct(self):
        left, right = self.a/"front.png", self.b/"front.png"
        right.write_bytes(left.read_bytes())
        self.assertTrue(exposure.compare(left, right)["pairs"][0]["same_file_bytes"])
        info = PngImagePlugin.PngInfo()
        info.add_text("run", "re-encoded")
        Image.new("RGB", (40, 24), (10,)*3).save(right, pnginfo=info)
        item, = exposure.compare(left, right)["pairs"]
        self.assertTrue(item["same_rgb"])
        self.assertFalse(item["same_file_bytes"])
        Image.new("RGB", (41, 24)).save(right)
        with self.assertRaisesRegex(ValueError, "Resolution"):
            exposure.compare(left, right)

    def test_manifest_and_sidecar_match_even_with_different_lighting(self):
        self.record(self.a)
        with self.assertRaisesRegex(ValueError, "one side"):
            exposure.compare(self.a, self.b)
        row = dict(camera=self.pose, scene_sha256="1"*64, exe_sha256="4"*64,
                   survey_sha256="3"*64, look="overcast", zone=1, dimensions="40,24",
                   aa="spatial", image_sha256=self.stamp(self.b))
        (self.b/"front.view.json").write_text(json.dumps(row), encoding="utf8")
        item, = exposure.compare(self.a, self.b)["pairs"]
        self.assertEqual(item["camera_check"], "pose")
        (self.b/"front.png").write_bytes((self.a/"front.png").read_bytes())
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            exposure.compare(self.a, self.b)

    def test_route_and_recorded_size_are_verified(self):
        self.record(self.a)
        self.record(self.b, views={"front": self.pose[:-1] + [41]})
        with self.assertRaisesRegex(ValueError, "camera"):
            exposure.compare(self.a, self.b)
        self.record(self.b, size="80,48")
        with self.assertRaisesRegex(ValueError, "Recorded size"):
            exposure.compare(self.a, self.b)
        self.record(self.b, scene="7"*64)
        with self.assertRaisesRegex(ValueError, "source_hash"):
            exposure.compare(self.a, self.b)

    def test_matching_folders_can_both_be_missing_a_recorded_view(self):
        for folder in (self.a, self.b):
            self.record(folder, views=dict(front=self.pose, other=self.pose),
                        sha256=dict(front=self.stamp(folder), other="0"*64))
        with self.assertRaisesRegex(ValueError, "Recorded views"):
            exposure.compare(self.a, self.b)
        result = exposure.compare(self.a, self.b, ["front"])
        self.assertEqual(len(result["pairs"]), 1)

    def test_studio_proof_requires_an_explicit_surface_edit(self):
        shot = dict(before=self.stamp(self.a), after=self.stamp(self.b), pose=self.pose, pixels=960)
        inputs = dict(scene="1"*64, exe="2"*64, base="3"*64, survey="4"*64)
        proof = dict(inputs=inputs, zone=1, look="golden", shots=dict(front=shot))
        (self.a.parent/"proof.json").write_text(json.dumps(proof), encoding="utf8")
        with self.assertRaisesRegex(ValueError, "survey"):
            exposure.compare(self.a, self.b)
        item, = exposure.compare(self.a, self.b, allow_survey_change=True)["pairs"]
        self.assertEqual(item["camera_check"], "pose")


if __name__ == "__main__":
    unittest.main()
