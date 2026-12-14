"""Contracts between an authored slope, its guide, its paint and the game."""
import json
from pathlib import Path
import runpy
import struct
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
studio = runpy.run_path(str(HERE / "asset-studio.py"))
skin = runpy.run_path(str(HERE / "asset-studio-skin.py"))
boxes, sections, wrap, terrain, pipe = (studio[n] for n in
                                         ("cuboids", "sections", "wrap", "maps", "pipeline"))
PART = dict(min=[1, 2, 1], max=[8, 6, 4], role="Armour", finish="Steel",
            cuts=[dict(edge="+y-x", depth=2, run=2)])


class Placement(unittest.TestCase):
    def test_game_lifts_follow_instance_order_skipping_props(self):
        scene = dict(assets=[dict(id="track", type="stock"), dict(id="crane", type="object"),
                             dict(id="pier", type="building")])
        with tempfile.TemporaryDirectory() as work, patch.object(pipe.subprocess, "run") as run:
            stage = Path(work)
            run.return_value.stdout = "[0, 1]\naccepted"
            self.assertEqual(pipe.fit_ground("source", scene, "checker", stage, 1),
                             ("accepted", dict(track=0, pier=1)))
            self.assertEqual(run.call_args.args[0][-2:], ["--fit-ground", "1"])
            self.assertTrue(run.call_args.kwargs["check"])
            self.assertEqual(list(stage.iterdir()), [])
            run.return_value.stdout = "[0, 0]\nreformatted"
            self.assertEqual(pipe.fit_ground("original", scene, "checker", stage, 1)[0], "original")

    def test_malformed_corrections_never_publish(self):
        scene = dict(assets=[dict(id="track", type="stock")])
        with tempfile.TemporaryDirectory() as work, patch.object(pipe.subprocess, "run") as run:
            for reply in ("[0, 1]\nresult", "[-1]\nresult", "[2]\nresult",
                          "[true]\nresult", "[0]\n", "invalid"):
                run.return_value.stdout = reply
                with self.subTest(reply=reply), self.assertRaises(ValueError):
                    pipe.fit_ground("input", scene, "checker", Path(work), 1)
            self.assertEqual(list(Path(work).iterdir()), [])


class Cutaways(unittest.TestCase):
    def test_local_planes_keep_correct_half_in_packed_body(self):
        n = 8
        views = [[[8] * n for _ in range(n)] for _ in range(3)]
        for index, axis in enumerate("xyz"):
            size = (n, n, n)
            cut = studio["cut_plane"](dict(cut=dict(axis=axis, at=3)), size)
            body, _ = studio["raster"].reconstruction(size, views, 2, False, cut=cut)
            self.assertEqual([i for i, c in enumerate(body) if c],
                             [i for i in range(n**3) if i // n**index % n < 3])

    def test_report_excludes_discarded_air_after_a_cut(self):
        levels = [dict(min=[0, 0, 0], max=[6, 6, 6], panel=0),
                  dict(min=[6, 0, 0], max=[8, 6, 6], panel=1)]
        asset = dict(id="test", raster=dict(interior=dict(decks=levels)), size=[8, 6, 6])
        scene = dict(assets=[asset, dict(id="second", raster={})])
        studio["cut_layout"](scene, "test", "x", "4")
        self.assertNotIn("cut", scene["assets"][1]["raster"])
        body = studio["inspection_body"](asset, bytes([1])+bytes(287))
        report = pipe.review(asset, dict(body, micro=0, comparisons=[]))
        self.assertEqual(report["cut"], dict(axis="x", at=4))
        self.assertEqual(report["rooms"], [dict(panel=0, empty=4*6*6-1)])
        for name in ("test", "missing"):
            with self.assertRaises(ValueError):
                studio["cut_layout"](scene, name, "x", "4")

    def test_bounds_and_deck_filter_follow_selected_axis(self):
        size = (9, 12, 4)
        self.assertEqual(studio["cut_plane"](dict(cut=9), size), (1, 9))
        for value in [False, dict(axis="z", at=5), dict(axis="xy", at=1), dict(axis="x", at=0)]:
            with self.subTest(value=value), self.assertRaises(ValueError):
                studio["cut_plane"](dict(cut=value), size)
        decks = [dict(min=[1, 6, 1], max=[6, 11, 3]), dict(min=[6, 0, 0], max=[8, 5, 3])]
        spec = dict(cut=dict(axis="x", at=5), interior=dict(decks=decks))
        asset = dict(id="test", raster=spec, size=size)
        self.assertEqual(studio["inspection_body"](asset, bytes(432))["decks"], [10])


class Parts(unittest.TestCase):
    def test_signed_distances_survive_crop_and_mirror(self):
        actual = set(boxes.part_cells(PART))
        self.assertEqual(len(actual), (7*4-4-2)*3)
        self.assertNotIn((4, 5, 2), actual)
        self.assertIn((5, 5, 2), actual)
        self.assertNotIn((2, 4, 2), actual)
        self.assertIn((3, 4, 2), actual)
        rev = dict(PART, cuts=[dict(edge="-y+x", depth=2, run=2)])
        self.assertEqual(set(boxes.part_cells(rev)), {(8-x, 7-y, z) for x, y, z in actual})
        cropped, dims, offset = boxes.group([PART], [0])
        self.assertEqual((dims, offset), ((7, 4, 3), (1, 2, 1)))
        self.assertEqual({(x+1, y+2, z+1) for x, y, z in cropped}, actual)

    def test_invalid_cut_and_empty_intersection(self):
        for cuts in ([dict(edge="+x-x", depth=1)], [dict(edge="+x+y", depth=True)],
                     [dict(edge="+y-x", depth=3, run=3)], [dict(edge="-x+y", depth=2, run=5)],
                     [dict(edge="+x+y", depth=1), dict(edge="+y+x", depth=1)],
                     [dict(edge=s+"y"+t+"z", depth=3) for s in "+-" for t in "+-"]):
            with self.subTest(cuts=cuts), self.assertRaises(ValueError):
                list(boxes.part_cells(dict(PART, max=[8, 6, 5], cuts=cuts)))

    def test_overlap_preserves_lower_roles_and_unpainted_export(self):
        base = dict(PART, cuts=[], role="Core")
        layers = boxes.volume_of([base, PART])
        self.assertEqual(layers[1, 5, 2] & 15, 2)
        self.assertEqual(layers[6, 5, 2] & 15, 1)
        asset = dict(id="test", type="building", size=[8, 6, 4], core_size=1, parts=[PART])
        inspection = []
        text = studio["body_ron"](asset, "Base", HERE, inspection)
        self.assertIn("voxels:Some", text)
        result = pipe.review(asset, inspection[0])
        self.assertEqual((result["edge_cuts"], result["clipped_cells"]), (1, 18))
        self.assertEqual(result["occupied"], 66)

    def test_resume_uses_clipped_guides_for_body_and_groups(self):
        asset = dict(id="test", type="building", at=[128, 128], size=[8, 6, 4], core_size=1,
                     parts=[PART], paint=dict(grid="body.png", groups=[dict(grid="trim.png", parts=[0])]))
        scene = dict(version=1, assets=[asset])
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            recipe = folder/"recipe.json"
            recipe.write_text(json.dumps(scene))
            def run(dest):
                pipe.run(recipe, scene, folder/dest, None, None, None, None, None,
                         studio["body_ron"], studio["paint_inputs"])
                return json.loads((folder/dest/"report.json").read_text())
            self.assertEqual(run("first")["target"], "body.png")
            expected = boxes.template(boxes.volume_of([PART]), asset["size"])
            self.assertEqual((folder/"first"/"guide.png").read_bytes(), expected)
            (folder/"body.png").write_bytes(expected)
            with patch.object(boxes, "read_paint", side_effect=ValueError("drift")):
                with self.assertRaisesRegex(ValueError, "drift"):
                    run("second")
                self.assertFalse((folder/"second").exists())
            with patch.object(boxes, "read_paint") as verify:
                result = run("second")
                verify.assert_called_once()
            self.assertEqual(result["inputs"], ["guide.png", "body.png"])
            self.assertEqual((result["target"], result["group"]), ("trim.png", 0))
            cells, dims, _ = boxes.group([PART], [0])
            self.assertEqual((folder/"second"/"guide.png").read_bytes(), boxes.template(cells, dims))


class Repaint(unittest.TestCase):
    def test_half_cell_votes_follow_cyclic_uv_on_every_axis(self):
        for axis in range(3):
            u, v = (axis+1) % 3, (axis+2) % 3
            a, b = (0, 3, 4, 5, 2*u), (0, 3, 4, 5, 2*v+1)
            protected = [(1, 3, 4, 5, 2*u), (0, 3, 4, 5, 2*axis), (0, 4, 5, 6, 2*u)]
            external = {a: 1, b: 1, protected[0]: 1, protected[1]: 1, protected[2]: 3}
            base = {k: bytes([4, 1, 2, 1]) for k in protected}
            source = {a: bytes([6, 6, 8, 8]), b: bytes([1]*4), **{k: bytes([8]*4) for k in protected}}
            region = dict(layer=0, sides=[skin["SIDES"][s[-1]] for s in (a, b)])
            result = skin["masked_paint"](base, source, external,
                                           dict(regions=[region], bands=[dict(region, axis="xyz"[axis])]))
            self.assertEqual(result[a], source[a])
            self.assertEqual(result[b], bytes([6, 8, 6, 8]))
            self.assertEqual({k: result[k] for k in protected}, base)

    def test_ivory_requires_explicit_opt_in_and_cannot_paint_locked_parts(self):
        bare, locked = (0, 0, 0, 0, 0), (0, 1, 0, 0, 0)
        exterior = {bare: 8, locked: -8}
        mask = dict(regions=[dict(layer=0)])
        data = {bare: bytes([1, 6, 6, 8]), locked: bytes([1]*4)}
        with self.assertRaises(ValueError):
            skin["masked_paint"]({}, data, exterior, mask)
        result = skin["masked_paint"]({}, data, exterior, mask, skin["WITH_IVORY"])
        self.assertEqual(result, {bare: data[bare]})
        with self.assertRaises(ValueError):
            skin["decode"](skin["pack"](data), exterior)

    def test_installed_spider_legs_match_and_pistons_keep_their_own_finish(self):
        raw = (HERE.parent/"data/asset-studio/spider/paint.bin").read_bytes()
        layers = {}
        for i in range(0, len(raw), 9):
            layers.setdefault(raw[i], []).append(raw[i+1:i+9])
        for leg in range(8):
            for piece in (1, 3, 5):
                self.assertEqual(layers[5*leg+piece], layers[piece])
            self.assertNotIn(5*leg+2, layers)
            self.assertNotIn(5*leg+4, layers)
        for panel in (41, 43):
            self.assertEqual(layers[panel], layers[panel+1])

    def test_repeat_honours_reversed_normals_quadrants_and_substrate(self):
        src = dict(layer=0, min=[0]*3, max=[2]*3, finishes=[6])
        mirror = dict(src, min=[3]*3, max=[5]*3, mirror_z=True)
        mask = dict(isolate=True, regions=[src, mirror])
        source = [(0, 0, 0, 0, side) for side in range(6)]
        target = [(0, 3, 3, 4, side ^ int(side >= 4)) for side in range(6)]
        rubber = (0, 1, 0, 0, 5)
        outside = (0, 7, 7, 7, 0)
        exterior = {k: 6 for k in source + target + [outside]}
        exterior[rubber] = 4
        plan = skin["stamp_plan"](exterior, mask)
        tile = bytes([1, 8, 9, 2])
        base = {k: bytes([4]*4) for k in (rubber, outside, target[-1])}
        data = skin["stamp_boxes"](base, {k: tile for k in source[:-1]}, plan)
        self.assertEqual(data[target[0]], bytes([9, 2, 1, 8]))
        self.assertEqual(data[target[2]], bytes([8, 1, 2, 9]))
        self.assertEqual(data[target[4]], tile)
        self.assertNotIn(target[5], data)
        self.assertEqual(data[rubber], base[rubber])
        self.assertEqual(data[outside], base[outside])
        for bad in ([src, src], [mirror], [dict(src, finishes=[-6])], [dict(src, finishes=[True])]):
            with self.assertRaises(ValueError):
                skin["stamp_plan"](exterior, dict(isolate=True, regions=bad))
        exterior[target[3]] = 4
        with self.assertRaisesRegex(ValueError, "missing"):
            skin["stamp_plan"](exterior, mask)

    def test_protected_change_rejected_even_when_record_is_erased(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)/"review"
            key = (0, 1, 2, 3, 5)
            with self.assertRaisesRegex(ValueError, "protected"):
                skin["review"](folder, b"", [(key, 1)], {key: bytes([6]*4)}, (1,), [], set())
            self.assertFalse(folder.exists())

    def test_nautilus_samples_source_pairs_before_classifying_paint(self):
        crawler = runpy.run_path(str(HERE / "asset-studio-crawler.py"))
        path = crawler["DIR"] / "art.png"

        def decode(source, width, rows, *, native_size):
            self.assertEqual(source, path)
            self.assertEqual((width, rows, native_size), (1548, 168, (1548, 1016)))
            rgb = [(255, 0, 255)] * (width * rows)
            # Two real samples that cross team/orange thresholds only with
            # the original paired chroma. The centre can be odd or even.
            rgb[13*width+365], rgb[13*width+364] = (34, 41, 48), (39, 47, 58)
            rgb[24*width+408], rgb[24*width+409] = (227, 177, 137), (228, 171, 124)
            return rgb

        with patch.object(crawler["grid"], "check_canvas", return_value=(1548, 1016)):
            pixels = crawler["sample_livery"](path, decode)
        self.assertEqual(len(pixels), 256*168)
        self.assertEqual(pixels[13*256+60], (33, 41, 50))
        self.assertEqual(pixels[24*256+67], (230, 176, 133))
        self.assertEqual(pixels[24*256+68], (255, 0, 255))

    def test_legacy_hubs_are_mirrored_on_outward_faces(self):
        raw = (HERE.parent/"data/asset-studio/crawler/paint.bin").read_bytes()
        hubs = {tuple(raw[i+1:i+5]): raw[i+5:i+9] for i in range(0, len(raw), 9) if raw[i+2] < 14
                and 41 <= raw[i+1] < 139}
        first = {(x, y, z, side): v for (x, y, z, side), v in hubs.items() if x < 79 and z < 20}
        self.assertTrue(first)
        self.assertEqual(len(hubs), len(first)*4)
        for (x, y, z, side), tile in first.items():
            self.assertEqual(side, 5)
            self.assertEqual(hubs[x+60, y, z, 5], tile)
            self.assertEqual(hubs[x, y, 79-z, 4], tile)
            self.assertEqual(hubs[x+60, y, 79-z, 4], tile)

    def test_partial_erase_and_band_validation(self):
        a, b = (0, 0, 0, 0, 0), (0, 1, 0, 0, 0)
        base = {a: bytes([2]*4), b: bytes([8]*4)}
        region = dict(layer=0, min=[0]*3, max=[1]*3)
        band = dict(region, axis="z")
        def apply(bands):
            return skin["masked_paint"](base, {}, {a: 1, b: 1}, dict(regions=[region], bands=bands))
        self.assertEqual(apply([]), {b: base[b]})
        for bands in ([band, band], [dict(band, max=[2]*3)], [dict(band, axis="x")]):
            with self.assertRaises(ValueError):
                apply(bands)


class Architecture(unittest.TestCase):
    def test_cut_corrects_one_bump_but_retains_a_shaft_and_two_piers(self):
        ideal = {(x, z) for x in range(14) for z in range(14) if x+z >= 4} - {(6, 6)}
        ideal |= {(x, z) for x in range(18, 22) for z in range(8)}
        self.assertEqual(sections.fit_facets(ideal | {(2, 1)}), ideal)
        self.assertEqual(sections.fit_facets(ideal), ideal)
        with self.assertRaises(ValueError):
            sections.fit_facets({(x, z) for x in range(16) for z in range(16) if x < 3 or z < 3})

    def test_small_open_slot_cannot_disappear_inside_the_area_budget(self):
        plane = {(x, z) for x in range(20) for z in range(20)}
        for slot in ({(10, z) for z in range(8)}, {(x, 9) for x in range(12, 20)}):
            with self.assertRaisesRegex(ValueError, "notch"):
                sections.fit_facets(plane - slot)
            with self.assertRaisesRegex(ValueError, "notch"):
                sections.fit_facets(plane - slot, plane - slot)
            self.assertEqual(sections.fit_facets(plane - slot, plane), plane)
        shallow = plane - {(10, 0)}
        with self.assertRaisesRegex(ValueError, "notch"):
            sections.fit_facets(shallow)
        self.assertEqual(sections.fit_facets(shallow, plane), plane)

    def test_no_implicit_smoothing_or_chroma_key_for_team(self):
        for bad in (dict(facets=True, smooth=1), dict(facets=1)):
            with self.assertRaises(ValueError):
                sections.envelopes([8]*3, dict(profiles=[dict(bad, boxes=[[0, 0, 6, 6]])]))
        for bad in ([255, 0, 255], [3, True, 5], [19, 20]):
            with self.assertRaises(ValueError):
                wrap.read_strips(None, None, bad)

    def test_square_uv_meets_at_all_four_corners(self):
        for i, point in enumerate(((1, 0), (1, 1), (0, 1), (-1, 1),
                                   (-1, 0), (-1, -1), (0, -1), (1, -1))):
            self.assertAlmostEqual(wrap.box_turn(*point) % 1, i / 8)
            x, z = point
            self.assertAlmostEqual(wrap.box_turn(x*1.00001, z) % 1, i / 8, places=5)
            self.assertAlmostEqual(wrap.box_turn(x, z*1.00001) % 1, i / 8, places=5)


class Map(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        self.out, self.mask = self.folder/"result", self.folder/"mask.json"
        self.mask.write_text(json.dumps(["10000000"] + ["0"*8]*6 + ["00000001"]))
        self.base = self.make("base", 89, 7)
        self.candidate = self.make("new", 281, 6)

    def make(self, name, elevation, material, ground=80):
        folder = self.folder/name
        folder.mkdir()
        (folder/"a.r16").write_bytes(struct.pack("<H", elevation)*64)
        (folder/"b.u8").write_bytes(bytes([material])*64)
        scene = dict(version=2, ground=ground, ceiling=384, focus=[128, 128], prompt=name,
                     terrain=dict(cell=64, samples=8, elevation="a.r16", materials="b.u8"))
        path = folder/"map.json"
        path.write_text(json.dumps(scene))
        return path

    def apply(self):
        return terrain.patch(self.base, self.candidate, self.mask, self.out, studio["load_json"],
                             studio["compile_scene"])

    def test_two_layer_patch_is_exact_outside_mask(self):
        self.assertEqual(self.apply(), dict(selected=2, changed=2, protected=62))
        recipe = studio["load_json"](self.out/"recipe.json")
        self.assertEqual(recipe["prompt"], "base")
        heights, materials = terrain.layers(recipe, self.out)
        self.assertEqual(heights, struct.pack("<64H", 281, *([89]*62), 281))
        self.assertEqual(materials, bytes([6]+[7]*62+[6]))
        report = terrain.review(recipe, self.out, self.out)["terrain"]
        self.assertEqual(report["largest_step_dm"], 192)
        self.assertEqual(report["step_counts"], dict(level=58, over_cell=6))
        with self.assertRaises(ValueError):
            self.apply()

    def test_cropped_patch_uses_both_strides_and_measures_the_outside_seam(self):
        scene = studio["load_json"](self.base)
        scene["terrain"]["samples"] = 12
        self.base.write_text(json.dumps(scene))
        (self.base.parent/"a.r16").write_bytes(struct.pack("<H", 89)*144)
        (self.base.parent/"b.u8").write_bytes(bytes([7])*144)
        heights = list(range(130, 194))
        (self.candidate.parent/"a.r16").write_bytes(struct.pack("<64H", *heights))
        for bad in (None, [-1, 0], [1, 5]):
            with self.assertRaisesRegex(ValueError, "origin"):
                terrain.patch(self.base, self.candidate, self.mask, self.out, studio["load_json"],
                              studio["compile_scene"], bad)
            self.assertFalse(self.out.exists())
        terrain.patch(self.base, self.candidate, self.mask, self.out, studio["load_json"],
                      studio["compile_scene"], [3, 1])
        actual = terrain.layers(studio["load_json"](self.out/"recipe.json"), self.out)
        h, m = [89]*144, [7]*144
        h[15], h[106], m[15], m[106] = 130, 193, 6, 6
        self.assertEqual(actual, (struct.pack("<144H", *h), bytes(m)))
        report = studio["load_json"](self.out/"patch.json")
        self.assertEqual(report["protected"], 142)
        self.assertEqual(report["boundary"], dict(pairs=8, max_before_dm=0, max_after_dm=104,
                         added_over_cell=4, removed_over_cell=0, steepest_pair=[[10, 8], [9, 8]]))

    def test_inner_cliff_does_not_count_as_a_seam(self):
        old = struct.pack("<9H", 80, 80, 80, 80, 180, 80, 80, 80, 80)
        flat = struct.pack("<9H", *([80]*9))
        self.assertEqual(terrain.seam_report(old, flat, 3, 8, bytes([1]*9))["pairs"], 0)
        edits = bytes([0]*4+[1]+[0]*4)
        self.assertEqual(terrain.seam_report(old, flat, 3, 8, edits)["removed_over_cell"], 4)

    def test_reject_bad_mask_and_foreign_datum_before_publish(self):
        for bad in (["0"*8]*7, ["0"*7+"2"]*8):
            self.mask.write_text(json.dumps(bad))
            with self.assertRaisesRegex(ValueError, "binary mask"):
                self.apply()
        self.candidate = self.make("datum", 121, 7, 96)
        with self.assertRaisesRegex(ValueError, "datum"):
            self.apply()
        self.assertFalse(self.out.exists())

    def test_roof_is_visible_only_in_overview(self):
        h, m = [80]*64, bytes([7])*64
        before = terrain.grade_images(h, m, 8, 64)
        after = terrain.grade_images(h, m, 8, 64, [dict(min=[0, 80, 0], max=[64, 288, 64],
                                                      material="steel")])
        self.assertNotEqual(before[0], after[0])
        self.assertEqual(before[1:], after[1:])
        self.assertEqual(h, [80]*64)


    def test_window_keeps_exact_rows_clips_blocks_and_omits_foreign_zones(self):
        scene = studio["load_json"](self.base)
        scene["terrain"]["samples"] = 10
        scene["zones"] = [{"name": "unrelated"}]
        scene["blocks"] = [
            dict(min=[0, 80, 90], max=[270, 90, 586], material="rock"),
            dict(min=[5, 80, 5], max=[12, 91, 12], material="rock")]
        (self.base.parent/"a.r16").write_bytes(struct.pack("<100H", *range(100, 200)))
        (self.base.parent/"b.u8").write_bytes(bytes([7, 6]*50))
        self.out.mkdir()
        text, report = terrain.window(scene, self.base.parent, self.out, [1, 1, 8],
                                      studio["compile_scene"])
        self.assertIn("min:(0,80,26),max:(206,90,512)", text)
        self.assertNotIn("unrelated", text)
        self.assertEqual(report["window"]["omitted_zones"], 1)
        self.assertEqual(report["terrain"]["height_range_dm"], [111, 188])
        self.assertEqual(report["terrain"]["blocks"], 1)
        self.assertEqual((self.out/"material-ids.u8").read_bytes(), bytes([6, 7]*32))
        self.assertEqual(scene["terrain"]["samples"], 10)
        with self.assertRaises(ValueError):
            terrain.crop(scene, self.base.parent, [3, 3, 8])

    def test_height_matches_integer_engine_interpolation(self):
        h = [10, 30, 50, 90]
        self.assertEqual(terrain.height_at(h, 2, 8, 0, 0), 10)
        self.assertEqual(terrain.height_at(h, 2, 8, 4, 4), 10)
        self.assertEqual(terrain.height_at(h, 2, 8, 8, 8), 45)
        self.assertEqual(terrain.height_at(h, 2, 8, 12, 12), 90)
        self.assertEqual(terrain.height_at(h, 2, 8, 15, 15), 90)

    def test_stock_mixed_with_authored_body_on_pavement_preserves_indices(self):
        source = studio["load_json"](self.base)
        source["blocks"] = [dict(min=[0, 89, 0], max=[200, 92, 200], material="concrete")]
        self.base.write_text(json.dumps(source))
        layout = dict(version=1, terrain=dict(map="base/map.json", window=[0, 0, 8]), assets=[
            dict(id="stock", type="stock", kind="Strider", at=[128, 128], yaw=1),
            dict(id="custom", type="building", size=[8, 6, 4], core_size=1, at=[256, 256], parts=[PART])])
        text = studio["compile_scene"](layout, self.folder)
        self.assertIn("kind:Strider, at:(128,92,128)", text)
        self.assertIn("kind:Base, at:(256,89,256)", text)
        self.assertIn("unit_yaws: [1,0]", text)
        self.assertIn("1: (size:(8,6,4)", text)
        source["blocks"][0]["max"][1] = 125
        self.base.write_text(json.dumps(source))
        with self.assertRaisesRegex(ValueError, "structure"):
            studio["compile_scene"](layout, self.folder)
        # Order-independent pavement slabs <= 4 dm above terrain succeed, while
        # stacked plinths climbing > 4 dm above terrain are rejected in any order.
        for slabs in (
            [dict(min=[0, 89, 0], max=[200, 91, 200], material="concrete"),
             dict(min=[0, 91, 0], max=[200, 93, 200], material="concrete")],
            [dict(min=[0, 91, 0], max=[200, 93, 200], material="concrete"),
             dict(min=[0, 89, 0], max=[200, 91, 200], material="concrete")],
        ):
            source["blocks"] = slabs
            self.base.write_text(json.dumps(source))
            self.assertIn("kind:Strider, at:(128,93,128)", studio["compile_scene"](layout, self.folder))
        for stacked in (
            [dict(min=[0, 89, 0], max=[200, 92, 200], material="concrete"),
             dict(min=[0, 92, 0], max=[200, 95, 200], material="concrete")],
            [dict(min=[0, 92, 0], max=[200, 95, 200], material="concrete"),
             dict(min=[0, 89, 0], max=[200, 92, 200], material="concrete")],
        ):
            source["blocks"] = stacked
            self.base.write_text(json.dumps(source))
            with self.assertRaisesRegex(ValueError, "structure"):
                studio["compile_scene"](layout, self.folder)

    def test_instance_stages_missing_art_inside_the_model_folder_only(self):
        model = dict(id="library", type="building", size=[8, 6, 4], core_size=1,
                     at=[156, 256], parts=[PART], paint=dict(grid="art.png"))
        template = dict(version=1, assets=[model])
        self.base.write_text(json.dumps(template))
        instance = dict(id="a", type="instance", at=[64, 64], recipe="base/map.json", asset="library")
        scene = self.folder/"layout.json"
        scene.write_text(json.dumps(dict(version=1, assets=[instance])))
        resolved, hashes = studio["load_layout"](scene)
        pipe.run(scene, resolved, self.out, None, None, None, None, None,
                 studio["body_ron"], studio["paint_inputs"], hashes)
        report = studio["load_json"](self.out/"report.json")
        self.assertEqual((report["status"], report["target"]), ("needs_art", "base/art.png"))
        self.assertTrue((self.out/"guide.png").is_file())
        self.assertFalse((self.base.parent/"art.png").exists())
        with self.assertRaises((ValueError, FileNotFoundError)):
            list(studio["cloud"].sources(self.base, template))
        for bad in ("../escape.png", "drawing.md", "folder.png"):
            (self.base.parent/"folder.png").mkdir(exist_ok=True)
            model["paint"]["grid"] = bad
            self.base.write_text(json.dumps(template))
            with self.assertRaises(ValueError):
                studio["load_layout"](scene)

    def test_resolve_local_model_once_and_limit_instance_overrides(self):
        model = dict(id="library", type="building", size=[8, 6, 4], core_size=1,
                     at=[156, 256], allied=False, yaw=3, parts=[PART], paint=dict(grid="art.png"))
        (self.base.parent/"art.png").write_bytes(b"placeholder")
        self.base.write_text(json.dumps(dict(version=1, assets=[model])))
        instance = dict(id="a", type="instance", at=[64, 64], recipe="base/map.json", asset="library")
        scene = self.folder/"layout.json"
        scene.write_text(json.dumps(dict(
            version=1,
            assets=[instance, dict(instance, id="b", at=[112, 256], allied=False, yaw=2)],
        )))
        resolved, hashes = studio["load_layout"](scene)
        a, b = resolved["assets"]
        self.assertEqual(a["paint"]["grid"], "base/art.png")
        self.assertEqual(b["paint"]["grid"], "base/art.png")
        self.assertEqual(a["at"], [64, 64])
        self.assertEqual(b["at"], [112, 256])
        self.assertNotIn("allied", a)
        self.assertNotIn("yaw", a)
        self.assertEqual((b["allied"], b["yaw"]), (False, 2))
        self.assertEqual(list(hashes), ["base/map.json"])
        for bad in (dict(instance, recipe="../other.json"), dict(instance, recipe="layout.json"),
                    dict(instance, recipe="base"), dict(instance, recipe=""),
                    dict(instance, parts=[]), dict(instance, asset="other")):
            scene.write_text(json.dumps(dict(version=1, assets=[bad])))
            with self.assertRaises(ValueError):
                studio["load_layout"](scene)
        for bad_path in ("", ".", "   ", 7, None):
            with self.assertRaises(ValueError):
                pipe.image_path(self.folder, bad_path)
        for bad_scene in (None, dict(assets="bad"), dict(assets=[dict(paint="bad")]),
                          dict(assets=[dict(paint=dict(grid=7))]),
                          dict(assets=[dict(paint=dict(groups="bad"))])):
            with self.assertRaises(ValueError):
                list(studio["cloud"].sources(self.base, bad_scene))
        with self.assertRaises(ValueError):
            studio["compile_scene"](dict(version=1, assets=[
                dict(id="bad", type="stock", kind="Tank,allied:false", at=[80, 80])]))
