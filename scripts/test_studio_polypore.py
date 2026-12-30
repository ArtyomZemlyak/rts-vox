"""Headless checks of the Studio recipe, inspection stream and shared body baker."""
import base64
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
RECIPE = HERE.parent / "data/asset-studio/polypore.json"
STUDIO = runpy.run_path(str(HERE / "asset-studio.py"))
LIVING = runpy.run_path(str(HERE / "living-veins.py"))
TAG = "surface:Some(Polypore)"


class Polypore(unittest.TestCase):
    def test_shared_voxels_and_inspection(self):
        spec, _ = STUDIO["load_layout"](RECIPE)
        inspection = []
        text = STUDIO["compile_scene"](spec, inspection=inspection)
        self.assertEqual(text.count(TAG), 1)
        self.assertIn("kind:Base", text)
        self.assertIn("cell_mm:Some(200)", text)
        raw = bytes.fromhex(re.search(r'voxels:Some\("([0-9a-f]+)"\)', text)[1])
        self.assertTrue(raw == LIVING["holdfast"]())
        self.assertEqual(sum(map(bool, raw)), 29962)
        self.assertEqual(raw.count(0x52), 343)
        body, = inspection
        runs = base64.b64decode(body["runs"])
        self.assertTrue(raw == b"".join(bytes([b])*n for n, b in zip(runs[::2], runs[1::2])))
        self.assertEqual(body["mm"], 200)
        self.assertEqual(body["size"], [58, 54, 52])
        report = STUDIO["pipeline"].review(spec["assets"][0], body)
        self.assertEqual(report["occupied"], 29962)
        self.assertEqual(report["roles"], {1: 29619, 2: 343})

    def test_instances_keep_the_surface_but_move_rotate_and_switch_team(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "source.json"
            source.write_bytes(RECIPE.read_bytes())
            recipe = Path(tmp) / "layout.json"
            placement = dict(type="instance", recipe="source.json", asset="shelf",
                             id="other", at=[128, 128], yaw=3, allied=False)
            recipe.write_text(json.dumps(dict(version=1, assets=[placement])), encoding="utf8")
            spec, sources = STUDIO["load_layout"](recipe)
            self.assertIn("source.json", sources)
            text = STUDIO["compile_scene"](spec)
            self.assertEqual(text.count(TAG), 1)
            self.assertIn("at:(128,80,128), allied:false", text)
            self.assertIn("unit_yaws: [3]", text)
            spec["assets"][0]["cell_mm"] = 100
            self.assertIn("cell_mm:Some(100)", STUDIO["compile_scene"](spec))

    def test_buttresses_add_real_tissue_but_leave_the_core_and_ground_contacts_alone(self):
        spec, _ = STUDIO["load_layout"](RECIPE)
        spec["assets"][0]["buttressed"] = True
        alternate = STUDIO["compile_scene"](spec)
        after = bytes.fromhex(re.search(r'voxels:Some\("([0-9a-f]+)"\)', alternate)[1])
        before = LIVING["holdfast"]()
        self.assertTrue(after == LIVING["holdfast"](buttressed=True))
        nx, ny = LIVING["NX"], LIVING["NY"]
        # In range_foundation::foot two upper rows also rank candidate
        # pile columns. Matching just the bottom silhouette is insufficient.
        for z in range(LIVING["NZ"]):
            start = z * ny * nx
            self.assertEqual(before[start:start + 3*nx], after[start:start + 3*nx], z)
        added = []
        for i, (a, b) in enumerate(zip(before, after, strict=True)):
            if a != b:
                self.assertEqual(a, 0)
                self.assertEqual(b & 15, 1)
                self.assertIn(i // nx % ny, range(3, 24))
                added.append(i)
        self.assertGreater(len(added), 3000)
        self.assertLess(len(added), 11000)
        LIVING["audit_body"](after)

        for label, grid in (("standard", before), ("buttressed", after)):
            scene = LIVING["checked_body"](alternate, grid, bake=True)
            self.assertTrue(LIVING["selected_grid"](scene, None) == grid)
            self.assertTrue(LIVING["selected_grid"](scene, label) == grid)
            self.assertTrue(LIVING["checked_body"](scene, grid) == scene)

    def test_invalid_surface_and_conflicting_sources_fail(self):
        spec, _ = STUDIO["load_layout"](RECIPE)
        for bad in (dict(type="unit"), dict(type="stock"), dict(type="object"),
                    dict(surface="Other"), dict(surface=None), dict(cell_mm=150),
                    dict(buttressed=1), dict(buttressed="true"),
                    dict(parts=[]), dict(raster={}), dict(size=[58, 54, 52]), dict(paint={})):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                STUDIO["compile_scene"](dict(spec, assets=[dict(spec["assets"][0], **bad)]))

    def test_ordinary_bodies_are_unmarked_and_unchanged(self):
        asset = dict(type="building", id="plain", at=[256, 256], size=[3, 3, 3], core_size=1,
                     parts=[dict(min=[0, 0, 0], max=[3, 3, 3], role="Core")])
        text = STUDIO["compile_scene"](dict(version=1, assets=[asset]))
        self.assertNotIn(TAG, text)
        self.assertEqual(STUDIO["body_ron"](asset, "Base", HERE),
                         "(size:(3,3,3),core_size:1,parts:[\n"
                         "        (min:(0,0,0),max:(3,3,3),role:Core),\n    ])")

    def test_blank_polypore_bakes_but_custom_tissue_requires_a_profile(self):
        standard = LIVING["holdfast"]()
        reinforced = LIVING["holdfast"](buttressed=True)
        select = LIVING["selected_grid"]
        replace = LIVING["checked_body"]
        header = "(unit_bodies:{0:(size:(58,54,52),core_size:7,cell_mm:Some(200),"
        def slot(payload):
            return header + TAG + ',voxels:Some("' + payload + '"))})'
        for payload in ("", "00" * len(standard)):
            blank = slot(payload)
            self.assertTrue(select(blank, None) == standard)
            self.assertTrue(replace(blank, standard, bake=True) == slot(standard.hex()))
        for grid in (standard, reinforced):
            scene = slot(grid.hex().upper())
            self.assertTrue(select(scene, None) == grid)
            self.assertTrue(replace(scene, grid) == scene)
        custom = bytearray(reinforced)
        custom[custom.index(0xF1)] = 0x81
        scene = slot(custom.hex())
        with self.assertRaisesRegex(ValueError, "--form"):
            select(scene, None)
        for form, expected in (("standard", standard), ("buttressed", reinforced)):
            self.assertTrue(replace(scene, select(scene, form), bake=True) == slot(expected.hex()))

    def test_rebake_only_edits_the_selected_hex_and_preserves_crlf(self):
        grid = LIVING["holdfast"]()
        replace = LIVING["checked_body"]
        header = "(unit_bodies:{\r\n// Studio\r\n0:(size:(58,54,52),core_size:7,cell_mm:Some(200),"
        trailer = '), 1:(voxels:Some("ab"),surface:Some(Polypore))})\r\n'
        scene = header + TAG + ',voxels:Some("ab")' + trailer
        baked = replace(scene, grid, bake=True)
        self.assertTrue(baked == scene.replace('"ab"', '"' + grid.hex() + '"', 1))
        self.assertTrue(replace(baked, grid) == baked)
        with self.assertRaises(ValueError):
            replace(scene.replace(TAG, "", 1), grid, bake=True)
        with self.assertRaises(ValueError):
            replace(scene, grid)


if __name__ == "__main__":
    unittest.main()
