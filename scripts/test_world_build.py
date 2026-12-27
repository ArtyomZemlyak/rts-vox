"""Exercise artist input and validation with small, non-square physical samples."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image

if __package__:
    from . import world_build as wb, world_survey as ws
    from .test_world_survey import sample_map
else:
    import world_build as wb
    import world_survey as ws
    from test_world_survey import sample_map


class PaintedSurvey(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.paint = self.root / "art"
        self.paint.mkdir()
        self.terrain = sample_map()
        self.scene = self.root / "map.ron"
        self.scene.write_bytes(b"fixture")
        self.out = self.root / "result"

    def read(self):
        return wb.read_masks(self.paint, self.terrain.height.shape)

    def test_paint_preserves_opaque_and_transparent_channel_boundaries(self):
        base = ws.compile_layers(self.terrain)
        # The ecological recipe can grow sparse or dense grass here.
        # Specify two known starting densities for the blend arithmetic.
        base[2, 0, 1:3, 0] = [255, 67]
        result = base.copy()
        stamp = Image.new("LA", (37, 19), (255, 0))
        stamp.putpixel((36, 18), (87, 255))
        stamp.putpixel((1, 0), (0, 128))
        stamp.putpixel((2, 0), (0, 128))
        stamp.save(self.paint / "grass.png")
        wb.apply_masks(result, self.read())
        base[2, -1, -1, 0] = 87
        base[2, 0, 1:3, 0] = [127, 33]
        np.testing.assert_array_equal(result, base)

    def test_blending_each_editable_field_preserves_every_other_component(self):
        base = ws.compile_layers(self.terrain)
        for name in ws.EDITABLE:
            with self.subTest(field=name):
                layer, channel = next((i, j) for i, layout in enumerate(ws.LAYERS)
                                      for j, field in enumerate(layout) if field == name)
                y, x = np.indices(self.terrain.height.shape)
                value = (x*29 + y*13).astype("u1")
                alpha = (x*17 + y*57).astype("u1")
                result = base.copy()
                wb.apply_masks(result, {name: (None, None, value, alpha)})
                expected = base.copy()
                c = expected[layer, :, :, channel]
                c[:] = np.rint(c + (value.astype(float)-c) * (alpha/255.))
                np.testing.assert_array_equal(result, expected)

    def test_bad_mask_is_never_silently_scaled_or_used_for_geometry(self):
        for name, mode, size, colour in (
            ("height_low", "L", (37, 19), 60), ("golden", "L", (37, 19), 60),
            ("grass", "L", (19, 37), 60), ("grass", "RGB", (37, 19), (1, 3, 5)),
            ("grass", "I;16", (37, 19), 258)
        ):
            with self.subTest(name=name, mode=mode), self.assertRaises(ValueError):
                path = self.paint / f"{name}.png"
                Image.new(mode, size, colour).save(path)
                self.read()
            path.unlink()

    def test_verified_camera_sidecar_tracks_exact_frame_and_pack(self):
        image = self.out / "view-01.png"
        exe = self.root / "client"
        exe.write_bytes(b"native")
        survey = self.root / "survey.bin"
        survey.write_bytes(b"terrain")
        pose = "6605,2571,1233,6249,550,-323,0,49"
        route = wb.world_proof.route_for(cameras=[pose])
        def record(scene, binary, folder, look, shots, size, **kwargs):
            self.assertEqual(shots, route)
            self.assertEqual(size, "1920,1080")
            self.assertEqual(kwargs["survey"], survey)
            self.assertEqual(kwargs["zone"], 7)
            folder.mkdir(exist_ok=True)
            image.write_bytes(b"frame")
        with patch.object(wb.world_capture, "capture_scene", side_effect=record), \
                patch.object(wb.subprocess, "run") as preview:
            wb.capture_views(self.scene, exe, self.out, "golden", route, 7, survey)
            self.assertIn(str(image), preview.call_args.args[0])
            data = json.loads(image.with_suffix(".view.json").read_bytes())
            self.assertEqual(data["camera"], list(route["view-01"]))
            self.assertEqual(data["image_sha256"], wb.digest(b"frame"))
            self.assertEqual(data["survey_sha256"], wb.digest(b"terrain"))
            self.assertEqual(data["exe_sha256"], wb.digest(b"native"))
            self.assertEqual(data["scene_sha256"], wb.digest(b"fixture"))
            self.assertEqual(data["zone"], 7)

    def test_same_pose_records_previous_frame_in_the_single_flight(self):
        route = wb.world_proof.route_for(["widepan", "widenearest", "wideout"])
        def record(*args, **kwargs):
            self.out.mkdir(exist_ok=True)
            for i, key in enumerate(route):
                Image.new("RGB", (8, 8), (0, i*5, 0)).save(self.out/f"{key}.png")
        with patch.object(wb.world_capture, "capture_scene", side_effect=record), \
             patch.object(wb.subprocess, "run"):
            wb.capture_views(self.scene, self.scene, self.out, "golden", route, 1, self.scene)
        def meta(key):
            return json.loads((self.out/f"{key}.view.json").read_bytes())
        self.assertNotIn("return_delta", meta("widenearest"))
        previous = meta("wideout")["return_delta"]
        self.assertEqual(previous["previous"], "widepan")
        self.assertEqual(previous["previous_sha256"], meta("widepan")["image_sha256"])
        self.assertEqual(previous["above_9"], 64)
        self.assertEqual(previous["centre_above_9"], 16)

    def test_rejects_pack_changed_while_taking_picture(self):
        path = self.root / "survey.bin"
        path.write_bytes(b"terrain")
        with patch.object(wb.world_capture, "capture_scene",
                          side_effect=lambda *a, **k: path.write_bytes(b"other pack")):
            with self.assertRaisesRegex(ValueError, "changed"):
                wb.capture_views(self.scene, self.scene, self.out, "dusk", {"zone": None}, 1, path)
        self.assertFalse((self.out / "zone.view.json").exists())

    def test_physical_digest_covers_generator_output_including_nonvisual_tags(self):
        key = wb.physical_digest(self.terrain)
        for column in ("height", "mat", "water", "flags"):
            t = sample_map()
            getattr(t, column)[0, 0] += 1
            self.assertNotEqual(wb.physical_digest(t), key)
        self.terrain.roads.append((3, [(2, 15), (22, 32)]))
        self.assertNotEqual(wb.physical_digest(self.terrain), key)

    def test_verify_is_read_only_and_rejects_stale_input_and_outputs(self):
        def run(**kwargs):
            return wb.compile_map(self.scene, self.out, exe=self.scene, **kwargs)
        with patch.object(ws, "sample", return_value=self.terrain), patch.object(wb.subprocess, "run") as check:
            self.assertEqual(run(), "built")
            pack = self.out / wb.PACK
            original = pack.stat().st_mtime_ns
            self.assertEqual(run(), "cached")
            self.scene.write_bytes(b"new roster")
            self.assertEqual(run(), "refreshed report")
            self.assertEqual(run(verify=True), "verified")
            self.assertEqual(pack.stat().st_mtime_ns, original)
            self.assertEqual(check.call_count, 4)
            (self.out / "height_dm.png").write_bytes(b"stale")
            with self.assertRaisesRegex(ValueError, "diagnostics"):
                run(verify=True)
            self.assertEqual((self.out / "height_dm.png").read_bytes(), b"stale")
            self.assertEqual(run(), "refreshed report")
            pack.write_bytes(b"stale")
            with self.assertRaisesRegex(ValueError, "stale"):
                run(verify=True)
            self.assertEqual(pack.read_bytes(), b"stale")
            self.assertEqual(run(), "built")
            Image.new("RGBA", (37, 19), (50, 50, 50, 255)).save(self.paint / "bedrock.png")
            self.assertEqual(run(paint=self.paint), "built")
            record = json.loads((self.out / wb.RECORD).read_bytes())
            self.assertEqual(set(record["inputs"]["paint"]), {"bedrock"})
            Image.new("L", (37, 19), 53).save(self.paint / "bedrock.png")
            with self.assertRaisesRegex(ValueError, "stale"):
                run(paint=self.paint, verify=True)
            with self.assertRaisesRegex(ValueError, "separate"):
                wb.compile_map(self.scene, self.paint, paint=self.paint)


if __name__ == "__main__":
    unittest.main()
