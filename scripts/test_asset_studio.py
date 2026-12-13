import base64
import copy
import json
from pathlib import Path
import runpy
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]
studio = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
raster = studio["raster"]
reconstruction = raster.reconstruction
compile_scene = studio["compile_scene"]
mask_terrain = studio["mask_terrain"]
terrain_cells = studio["terrain_cells"]


class AssetStudioTests(unittest.TestCase):
    def setUp(self):
        self.spec = json.loads((ROOT / "data/asset-studio/quarry.json").read_text(encoding="utf-8"))

    def test_compiles_all_four_kinds_deterministically(self):
        scene = compile_scene(self.spec)
        self.assertEqual(scene, compile_scene(json.loads(json.dumps(self.spec))))
        self.assertIn("heightfield: Some(", scene)
        self.assertIn("(kind:Tank, at:(218,80,303)", scene)
        self.assertIn("(kind:Base, at:(323,80,302)", scene)
        self.assertIn("(min:(139,80,313),max:(169,88,343),material:6)", scene)

    def test_protects_every_sample_outside_mask_and_ignores_candidate_placements(self):
        candidate = copy.deepcopy(self.spec)
        candidate["terrain"]["legend"]["."] = [125, "grass"]
        candidate["assets"].clear()
        mask = ["0" * 16] * 16
        mask[6] = "0000100000000000"
        merged = mask_terrain(self.spec, candidate, mask)
        _, before = terrain_cells(self.spec["terrain"])
        _, after = terrain_cells(merged["terrain"])
        self.assertEqual(merged["assets"], self.spec["assets"])
        self.assertEqual(after[6][4], [125, "grass"])
        self.assertEqual([(x, z) for z in range(16) for x in range(16)
                          if before[z][x] != after[z][x]], [(4, 6)])

    def test_rejects_fractional_object_scale(self):
        self.spec["assets"][2]["scale"] = 1.5
        with self.assertRaisesRegex(ValueError, "object scale"):
            compile_scene(self.spec)

    def test_authored_unit_can_specify_finish_scale_and_loadout(self):
        unit = self.spec["assets"][0]
        unit.update(cell_mm=200, loadout="Annihilation")
        unit["parts"][0]["finish"] = "Rubber"
        scene = compile_scene(self.spec)
        self.assertIn("cell_mm:Some(200)", scene)
        self.assertIn("weapon:Some(Annihilation)", scene)
        self.assertIn("role:Armour,finish:Some(Rubber)", scene)
        unit["cell_mm"] = 150
        with self.assertRaisesRegex(ValueError, "100 or 200 mm"):
            compile_scene(self.spec)

    def test_body_views_keep_clearance_and_protect_every_unmasked_voxel(self):
        size = (8, 6, 8)
        front = [[8] * 8 for _ in range(6)]
        front[-1][2:6] = [0] * 4
        front[-2][2:6] = [0] * 4
        views = (front, [[8] * 8 for _ in range(6)], [[8] * 8 for _ in range(8)])
        before, fuel = reconstruction(size, views, 2, True)
        paint = tuple([[7 if code else 0 for code in row] for row in view] for view in views)
        mask = [((0, 3, 0), (4, 6, 8))]
        edited, edited_fuel = reconstruction(size, views, 2, True, paint, mask)
        self.assertEqual(fuel, edited_fuel)
        self.assertEqual(sum(bool(code) for code in before), 8 * 6 * 8 - 8 * 2 * 4)
        self.assertEqual(before[3 * 6 * 8], 0)
        self.assertTrue(any(x != y for x, y in zip(before, edited)))
        for index, (old, new) in enumerate(zip(before, edited)):
            x, y = index % 8, index // 8 % 6
            self.assertEqual(old & 15, new & 15)
            if x >= 4 or y < 3:
                self.assertEqual(old, new)
        misaligned = (front, [[0] * 8 for _ in range(6)], paint[2])
        with self.assertRaisesRegex(ValueError, "paint pass.*silhouette mismatch"):
            reconstruction(size, views, 2, True, misaligned, mask)

    def test_detail_panel_classifies_finishes_and_preserves_a_recess(self):
        for rgb, finish in [((243, 103, 26), raster.ENAMEL), ((163, 74, 22), raster.COPPER),
                            ((13, 69, 103), raster.SMOKED), ((61, 190, 197), raster.DISPLAY),
                            ((201, 202, 205), raster.ALLOY), ((67, 78, 82), raster.SLATE)]:
            self.assertEqual(raster.material(rgb), finish)
        size = (9, 9, 9)
        views = [[[8] * 9 for _ in range(9)] for _ in range(3)]
        views[2][4][4] = raster.SMOKED
        data, _ = reconstruction(size, views, 2, False, detailed=True)
        self.assertEqual(data[(4 * 9 + 8) * 9 + 4], 0)
        self.assertEqual(data[(4 * 9 + 7) * 9 + 4] >> 4, raster.SMOKED)
        self.assertEqual(data[(4 * 9 + 8) * 9 + 3] >> 4, raster.IVORY)

    def test_deck_atlas_uses_the_selected_quadrant_and_rejects_bad_plans(self):
        n = raster.PANEL
        pixels = [(255, 0, 255)] * (4 * n * n)
        for z in range(16, 176):
            for x in range(16, 176):
                color = (0, 0, 0)
                if x < 36:
                    color = (255, 255, 255)
                elif z >= 136:
                    color = (255, 134, 0)
                pixels[(n + z) * 2 * n + n + x] = color
        grid = raster.read_deck(pixels, 3, (8, 8))
        self.assertEqual(grid[0][0], raster.WALL)
        self.assertEqual(grid[2][4], raster.AIR)
        self.assertEqual(grid[7][4], raster.MACHINE)
        with self.assertRaisesRegex(ValueError, "empty silhouette"):
            raster.read_deck(pixels, 1, (8, 8))
        with self.assertRaisesRegex(ValueError, "magenta"):
            raster.read_deck([(0, 0, 0)] * len(pixels), 0, (8, 8))

    def test_decks_are_physical_connected_and_protected_during_repainting(self):
        n = 16
        views = [[[8] * n for _ in range(n)] for _ in range(3)]
        plan = [[raster.AIR] * 12 for _ in range(12)]
        for row in plan[2:9]:
            row[1:5] = [raster.MACHINE] * 4
            row[8] = raster.WALL
        decks = [((2, 2, 2), (14, 12, 14), plan)]
        params = ((n, n, n), views, 2, True)
        before, fuel = reconstruction(*params, detailed=True, decks=decks)
        def code(x, y, z):
            return before[(z * n + y) * n + x]
        self.assertEqual(code(9, 6, 8), 0)
        self.assertEqual(code(10, 6, 8) >> 4, raster.IVORY)
        self.assertEqual(code(*fuel) & 15, raster.ENGINE)
        self.assertIn(fuel[0], range(3, 7))
        self.assertTrue(all(code(x, 15, z) for x in range(n) for z in range(n)))
        self.assertIn(raster.SENSOR, [code(x, 15, z) & 15 for x in range(n) for z in range(n)])
        paint = [[[raster.ENAMEL] * n for _ in range(n)] for _ in range(3)]
        after, anchor = reconstruction(*params, paint, [((4, 15, 4), (7, 16, 8))],
                                       detailed=True, decks=decks)
        self.assertEqual(fuel, anchor)
        changes = {i for i, (a, b) in enumerate(zip(before, after)) if a != b}
        self.assertEqual(changes, {(z * n + 15) * n + x for x in range(4, 7) for z in range(4, 8)})
        self.assertTrue(all((after[i] & 15) == (before[i] & 15) for i in changes))
        cut, _ = reconstruction(*params, detailed=True, decks=decks, cut=10)
        self.assertTrue(all(not c for i, c in enumerate(cut) if i // n % n >= 10))

    def test_offline_preview_roundtrips_long_runs_and_escapes_asset_ids(self):
        asset = {"size": [8, 8, 8], "id": "</script><p>", "raster": {}}
        data = bytes([0] * 300 + [0xe1] * 212)
        record = studio["inspection_body"](asset, data)
        runs = base64.b64decode(record["runs"])
        restored = b"".join(bytes([code]) * n for n, code in zip(runs[::2], runs[1::2]))
        self.assertEqual(restored, data)
        page = studio["inspection_page"]([record])
        self.assertNotIn(asset["id"], page)
        self.assertNotIn("__BODIES__", page)
        with self.assertRaisesRegex(ValueError, "raster body"):
            studio["inspection_page"]([])


    def test_reverse_elevations_and_underside_align_to_the_right_axis(self):
        n = 9
        views = [[[8] * n for _ in range(n)] for _ in range(3)]
        reverse = copy.deepcopy(views)
        for i, face in enumerate(reverse):
            face[3][2] = [raster.ENAMEL, raster.COPPER, raster.DISPLAY][i]
        buf, _ = reconstruction((n, n, n), views, 2, False, detailed=True, reverse=reverse)
        def finish(x, y, z):
            return buf[(z * n + y) * n + x] >> 4
        self.assertEqual(finish(0, 5, 6), raster.ENAMEL)
        self.assertEqual(finish(6, 5, 8), raster.COPPER)
        self.assertEqual(finish(2, 0, 5), raster.DISPLAY)
        self.assertEqual(finish(8, 5, 6), raster.IVORY)
        self.assertEqual(finish(6, 5, 0), raster.IVORY)
        self.assertEqual(finish(2, 8, 5), raster.IVORY)
        reverse[1] = [[0] * n for _ in range(n)]
        with self.assertRaisesRegex(ValueError, "reverse pass.*panel 2"):
            reconstruction((n, n, n), views, 2, False, detailed=True, reverse=reverse)

    def test_sheet_finds_a_real_gutter_if_a_sprite_crosses_a_third(self):
        def read(_, width, height):
            pixels = [(255, 0, 255)] * (width * height)
            for y in range(20, height - 20):
                for left, right, color in [(20, height - 30, (30, 34, 41)),
                                           (height - 5, 2 * height - 3, (224, 218, 198)),
                                           (2 * height + 8, width - 8, (29, 186, 168))]:
                    pixels[y * width + left:y * width + right] = [color] * (right - left)
            return pixels
        for grid, finish in zip(raster.read_views(Path("test"), (9, 8, 7), read), (4, 8, 7)):
            self.assertTrue(all(c == finish for row in grid for c in row))


    def test_failed_validation_does_not_replace_scene(self):
        publish = studio["publish"]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "scene.ron"
            path.write_text("previous")
            with patch.object(sys.modules["subprocess"], "run", side_effect=ValueError("rejected")):
                with self.assertRaisesRegex(ValueError, "rejected"):
                    publish(path, "candidate", "checker")
            self.assertEqual(path.read_text(), "previous")
            self.assertEqual(list(path.parent.iterdir()), [path])

    def test_baked_kilometre_dimensions_and_layer_validation(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            spec = {
                "version": 2, "ground": 256, "ceiling": 832, "focus": [5000, 5000],
                "terrain": {"cell": 10, "samples": 1000, "elevation": "height.r16", "materials": "material.u8"},
            }
            count = 1000 * 1000
            (path / "height.r16").write_bytes(struct.pack("<H", 256) * count)
            (path / "material.u8").write_bytes(bytes([7]) * count)
            scene = compile_scene(spec, path)
            self.assertIn("size: (10000,832,10000)", scene)
            self.assertIn('packed: "' + '1007' * count + '"', scene)
            (path / "material.u8").write_bytes(bytes([7]) * (count - 1))
            with self.assertRaisesRegex(ValueError, "1000000 bytes"):
                compile_scene(spec, path)


if __name__ == "__main__":
    unittest.main()
