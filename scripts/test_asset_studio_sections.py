import hashlib
import itertools
import json
import re
import runpy
import tempfile
import unittest
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
studio = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
sec, wrap, raster, pipe = (studio[n] for n in ("sections", "wrap", "raster", "pipeline"))
DEMO = ROOT / "data/asset-studio/eclipse"


class SectionsTests(unittest.TestCase):
    def setUp(self):
        self.size = (12, 10, 12)
        self.stack = {
            "profiles": [{"boxes": [[0, 0, 12, 12]]}, {"boxes": [[2, 2, 10, 10]]}],
            "layers": [[3, 0], [8, 0, 1], [10, 1]],
            "air": [{"min": [5, 0, 5], "max": [7, 10, 7]}],
        }
        self.masks = sec.envelopes(self.size, self.stack)

    def test_distance_interpolation_preserves_void_and_endpoints(self):
        solid = sec.assemble(self.size, self.stack, self.masks)
        footprints = [{(x, z) for x, y, z in solid if y == level} for level in range(10)]
        hole = {(x, z) for x in (5, 6) for z in (5, 6)}
        self.assertEqual(footprints[0], self.masks[0] - hole)
        self.assertEqual(footprints[-1], self.masks[1] - hole)
        self.assertTrue(all(b <= a for a, b in itertools.pairwise(footprints)))
        self.assertTrue(all(not p & hole for p in footprints))
        self.assertGreater(len(set(map(len, footprints))), 2)

    def test_detached_and_missing_layers_fail(self):
        self.stack["layers"][-1][0] = 9
        with self.assertRaisesRegex(ValueError, "height"):
            sec.assemble(self.size, self.stack, self.masks)
        self.stack["layers"] = [[10, 0]]
        self.stack["air"] = [{"min": [5, 0, 0], "max": [7, 10, 12]}]
        with self.assertRaisesRegex(ValueError, "disconnected|detached"):
            sec.assemble(self.size, self.stack, self.masks)

    def test_sections_recover_hidden_empty_volume_without_changing_projections(self):
        spec = {"layers": [[10, 0]], "air": [{"min": [3, 3, 3], "max": [9, 7, 9]}]}
        solid = sec.assemble(self.size, spec, self.masks)
        _, base = sec.project(self.size, solid)
        hull = raster.hull(self.size, base[:3])
        self.assertEqual(len(hull) - len(solid), 144)
        vol, _ = raster.reconstruction(
            self.size, base[:3], 2, False, locked=True, reverse=base[3:], geometry=solid
        )
        self.assertEqual(sum(bool(x) for x in vol), len(solid))

    def test_mask_registration_and_symmetry(self):
        self.stack["symmetry"] = "xz"
        cols, pitch, x0, y0 = sec.frame(self.size)
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "test.png"
            path.write_bytes(sec.guide(self.size, self.masks))

            def shifted(_, width, height, **kwargs):
                pixels = [sec.grid.KEY] * (width * height)
                for i, mask in enumerate(self.masks):
                    for x, z in mask:
                        for k in range(pitch):
                            start = (y0 + z * pitch + k) * width + i * cols + x0 + (x + 1) * pitch
                            pixels[start : start + pitch] = [(255, 255, 255)] * pitch
                return pixels

            masks, stats = sec.sample(path, self.size, self.stack, shifted, self.masks)
            self.assertEqual(masks, self.masks)
            self.assertEqual(stats[0]["translation"], [-1, 0])

    def test_compact_console_has_screen_and_caps(self):
        plan = [[raster.CONSOLE] * 3]
        self.assertEqual(raster.furnishing(plan, 1, 0, 4, 12, True), raster.DISPLAY)
        self.assertNotEqual(raster.furnishing(plan, 0, 0, 4, 12, True), raster.DISPLAY)
        self.assertNotEqual(raster.furnishing(plan, 1, 0, 4, 12), raster.DISPLAY)

    def test_cylindrical_lining_never_paints_hidden_bulk(self):
        self.stack["layers"] = [[10, 0]]
        solid = sec.assemble(self.size, self.stack, self.masks)
        strips = [[[c] * 10 for _ in range(10)] for c in (8, 9, 11)]
        band = {
            "min": [0, 0, 0],
            "max": list(self.size),
            "repeat": 4,
            "panel": 1,
            "radius": 3,
            "inside": 2,
        }
        paint, marks = wrap.coat(solid, self.size, [], [band], strips)
        self.assertEqual(paint[4, 5, 5], 11)
        self.assertEqual(paint[0, 5, 5], 9)
        self.assertNotIn((2, 5, 5), paint)
        self.assertFalse(marks)
        with self.assertRaisesRegex(ValueError, "overlap"):
            wrap.coat(solid, self.size, [], [band, band], strips)

    def test_continuous_light_does_not_inflate_local_jewel(self):
        strip = [[8] * 20 for _ in range(16)]
        strip[2] = [raster.DISPLAY] * 19 + [8]
        strip[9] = [raster.DISPLAY] * 10 + [8] * 10
        self.assertEqual(wrap.continuous_lights(strip, 8), {1})


class WorkflowTests(unittest.TestCase):
    def test_missing_sections_is_an_offline_request_only(self):
        scene = studio["load_json"](DEMO / "eclipse.json")
        with tempfile.TemporaryDirectory() as root:
            folder = Path(root)
            output = folder / "variant"
            recipe = folder / "recipe.json"
            recipe.write_text(json.dumps(scene))

            def unexpected(*args):
                self.fail("unexpected tool call")

            pipe.run(
                recipe, scene, output, None, unexpected, unexpected, unexpected, unexpected, unexpected
            )
            report = studio["load_json"](output / "report.json")
            self.assertEqual(report["channel"], "sections")
            self.assertFalse((output / "scene.ron").exists())

            def pixels(path):
                # grid.png emits a single IDAT. Ignore zlib version differences.
                header, data = path.read_bytes().split(b"IDAT", 1)
                return header[:-4], zlib.decompress(data)

            self.assertEqual(pixels(output / "guide.png"), pixels(DEMO / "layout.png"))

    def test_failed_validation_does_not_publish(self):
        with tempfile.TemporaryDirectory() as root:
            output = Path(root) / "bake"
            recipe = DEMO / "eclipse.json"

            def reject(*args):
                raise ValueError("failed checker")

            with self.assertRaisesRegex(ValueError, "failed checker"):
                pipe.run(recipe, {"assets": []}, output, None, None, lambda *a: "", None, reject, None)
            self.assertFalse(output.exists())

    def test_demo_checksums_match_files(self):
        report = studio["load_json"](DEMO / "report.json")
        self.assertEqual(len(report["bodies"][0]["sections"]), 6)
        files = {"eclipse.json": report["recipe_sha256"], **report["sources"]}
        for name, digest in files.items():
            self.assertEqual(hashlib.sha256((DEMO / name).read_bytes()).hexdigest(), digest, name)

    def test_demo_matches_engine_volume_report_and_open_passage(self):
        source = (DEMO / "eclipse.ron").read_text()
        voxels = bytes.fromhex(re.search(r'voxels:Some\("([0-9a-f]+)"', source)[1])
        micro = re.search(r'micro:"([0-9a-f]+)"', source)[1]
        asset = studio["load_json"](DEMO / "eclipse.json")["assets"][0]
        body = studio["inspection_body"](asset, voxels)
        body.update(micro=len(micro) // 10, comparisons=[])
        report = pipe.review(asset, body)
        expected = studio["load_json"](DEMO / "report.json")["bodies"][0]
        for key in (
            "occupied",
            "detail_faces",
            "occupancy_sha256",
            "roles_sha256",
            "rooms",
            "extra_if_filled",
            "occluded_surface_cells",
        ):
            self.assertEqual(report[key], expected[key])
        self.assertGreater(report["extra_if_filled"], 30000)
        self.assertEqual(len(report["rooms"]), 4)
        self.assertTrue(all(r["empty"] > 1000 for r in report["rooms"]))
        self.assertEqual(body["decks"], [22, 41])
        for z in range(64):
            for y in range(46):
                self.assertFalse(any(voxels[(z * 64 + y) * 64 + 24 : (z * 64 + y) * 64 + 40]))
        for z in range(23, 41):
            for y in range(46, 64):
                self.assertFalse(any(voxels[(z * 64 + y) * 64 + 23 : (z * 64 + y) * 64 + 41]))
