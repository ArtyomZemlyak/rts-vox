import json
import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


skin = runpy.run_path(str(Path(__file__).with_name("asset-studio-skin.py")))


class StockSkinTests(unittest.TestCase):
    def test_project_keeps_only_the_outer_face_and_reverses_the_opposite_view(self):
        def face(layer, z, sign):
            return ([layer, 0, 0, 0, 4 if sign > 0 else 5], 1, (0, 0, z),
                    (1, 0, 0), (0, 1, 0), (0, 0, sign))
        panels, _ = skin["project"]([face(0, 0, -1), face(1, -1, -1), face(2, 1, 1)])
        self.assertEqual(len(panels[1]), 4)
        self.assertEqual({value[2][0] for value in panels[1].values()}, {1})
        self.assertEqual({value[2][0] for value in panels[4].values()}, {2})
        self.assertEqual(panels[1][min(panels[1])][3], 2)
        self.assertEqual(panels[4][min(panels[4])][3], 3)

    def test_encode_addresses_local_quadrants_and_rejects_spill(self):
        encode = skin["encode"]
        with patch.dict(encode.__globals__, EDGE=24):
            owner = (3, 5, 6, 7, 0)
            marks = {(i, 1): (0, 1, owner, i, 1) for i in range(4)}
            colours = [(33, 108, 136), (255, 116, 10), (200, 201, 202), (230, 219, 191)]
            pixels = [skin["grid"].KEY] * (72 * 48)
            for x, colour in enumerate(colours):
                for v in range(6, 12):
                    start = v * 72 + 6 * x
                    pixels[start:start+6] = [colour]*6
            self.assertEqual(encode([marks], 12, pixels), bytes((*owner, 1, 9, 13, 8)))
            del marks[0, 1]
            with self.assertRaisesRegex(ValueError, "drifted"):
                encode([marks], 12, pixels)

    def test_continuous_trim_never_paints_an_interior_or_locked_face(self):
        bridge = skin["continue_trim"]
        stripe = [9]*4
        front = {(0, 3, 1, 0, 0): stripe, (0, 2, 2, 0, 0): stripe}
        step = (0, 3, 1, 0, 2)
        self.assertEqual(dict(bridge(front, dict.fromkeys(front, 1) | {step: 1})), {step: stripe})
        self.assertFalse(dict(bridge(front, dict.fromkeys(front, 1) | {step: -1})))
        self.assertFalse(dict(bridge(front, {})))
        front[0, 2, 2, 0, 0] = [8]*4
        self.assertFalse(dict(bridge(front, dict.fromkeys(front, 1) | {step: 1})))

    def test_isolated_layer_can_remove_an_old_mark_without_changing_other_layers(self):
        old = {(0, 4, 0, 0, 2): b"\x08"*4, (1, 0, 3, 0, 0): b"\x08"*4}
        new = {(0, 4, 0, 0, 2): b"\x09"*4, (1, 2, 3, 0, 0): b"\x0a"*4}
        updated = skin["merge_layers"](old, new, {1})
        expected = {(0, 4, 0, 0, 2): b"\x08"*4, (1, 2, 3, 0, 0): b"\x0a"*4}
        self.assertEqual(updated, expected)
        self.assertEqual(skin["decode"](skin["pack"](updated), dict.fromkeys(updated, 1)), expected)

    def test_rejects_stale_unordered_or_invalid_paint(self):
        k = (1, 2, 3, 4, 5)
        record = bytes((*k, 1, 8, 9, 13))
        for data, shell in [(record, {}), (record, {k: -1}), (record*2, {k: 1}),
                            (record[:-1], {k: 1}), (record[:-1]+bytes([0]), {k: 1})]:
            with self.assertRaises(ValueError):
                skin["decode"](data, shell)

    def test_stock_projection_keeps_special_finishes_and_hidden_quadrants(self):
        encode = skin["encode"]
        with patch.dict(encode.__globals__, EDGE=12):
            owner = (0, 1, 2, 3, 4)
            panel = {(0, 0): (0, 1, owner, 2, 1), (1, 0): (0, 1, (0, 2, 2, 3, 4), 2, 3)}
            pixels = [skin["grid"].KEY] * (36 * 24)
            for y in range(6):
                pixels[y*36:y*36+12] = [(255, 116, 10)]*12
            self.assertEqual(encode([panel], 12, pixels), bytes((*owner, 1, 1, 9, 1)))

    @staticmethod
    def cube(layer, finish=1):
        faces = []
        axes = [(1, 0, 0), (0, 1, 0), (0, 0, 1)]
        for side in range(6):
            axis = side//2
            n = tuple(v * (-1 if side % 2 else 1) for v in axes[axis])
            faces.append(((layer, 0, 0, 0, side), finish, tuple(c/2 for c in n),
                          axes[(axis+1) % 3], axes[(axis+2) % 3], n))
        return faces

    def test_recipe_can_mask_opposite_faces_of_one_layer_without_overpainting(self):
        faces = self.cube(0, 8)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "steps.json"
            steps = []
            for name, side in (("body", "+x"), ("tracks", "-x")):
                mask = root / f"{name}.json"
                mask.write_text(json.dumps(dict(regions=[dict(layer=0, sides=[side])])))
                steps.append(dict(art=f"{name}.png", mask=mask.name))
            path.write_text(json.dumps(steps))
            with self.assertRaisesRegex(ValueError, "paintable"):
                skin["recipe_guides"](path, faces, root/"guides")
            allowed = skin["WITH_IVORY"]
            def bake(panels, pitch, art, *args):
                code = 1 if art.stem == "body" else 2
                return skin["pack"]({k: [code]*4 for k, *_ in faces})
            with patch.dict(skin["bake_recipe"].__globals__, bake=bake):
                actual = skin["bake_recipe"](path, faces, [], allowed)
                expected = skin["pack"]({faces[i][0]: [i+1]*4 for i in range(2)})
                self.assertEqual(actual, expected)
                with self.assertRaisesRegex(ValueError, "output"):
                    skin["bake_recipe"](path, faces, [mask.resolve()], allowed)

    def test_recipe_checks_masks_against_each_other_and_whole_parts_before_writes(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"steps.json"
            (path.parent/"mask.json").write_text(json.dumps(dict(regions=[dict(layer=0)])))
            area = dict(art="a.png", mask="mask.json")
            whole = dict(art="b.png", parts=[0])
            dest = path.parent/"guides"
            for steps in [[area, area], [area, whole], [whole, area]]:
                path.write_text(json.dumps(steps))
                with self.assertRaisesRegex(ValueError, "overwrite"):
                    skin["recipe_guides"](path, self.cube(0), dest)
                self.assertFalse(dest.exists())
            path.write_text(json.dumps([dict(area, mask="../elsewhere.json")]))
            with self.assertRaisesRegex(ValueError, "local"):
                skin["recipe_guides"](path, self.cube(0), dest)

    def test_inventory_measures_occlusion_and_groups_matching_shells(self):
        groups = list(skin["inventory"](self.cube(0, -1) + self.cube(1) + self.cube(2)))
        self.assertEqual(groups[0]["paintable"], 0)
        self.assertEqual(groups[1], {"layers": [1, 2], "size": [1, 1, 1],
                                     "paintable": 6, "visible": [0, 6]})

    def test_centre_sampling_rounds_pixel_ties_consistently(self):
        sample = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))["centre_samples"]
        raw = bytes(range(24))
        self.assertEqual(sample(raw, 4, 2, 2, 1), [(15, 16, 17), (21, 22, 23)])
        self.assertEqual(sample(raw, 4, 2, 8, 2)[:3], [(0, 1, 2), (0, 1, 2), (3, 4, 5)])

    def test_isolated_parts_show_hidden_faces_and_only_stamp_exact_matches(self):
        faces = self.cube(0, -1) + self.cube(1) + self.cube(2) + self.cube(3, 6)
        sheet = skin["part_sheet"]
        panels, pitch, groups = sheet(faces, [1, 3], True)
        self.assertEqual(groups, {1: 1, 2: 1, 3: 3})
        self.assertGreater(pitch, 10)
        for panel in panels:
            self.assertEqual(len(panel), 8)
            self.assertEqual({(v[2][0], v[3]) for v in panel.values()},
                             {(i, q) for i in (1, 3) for q in range(4)})
        key = (0, 0, 0, 4)
        old = {(2, *key): b"abcd", (4, *key): b"keep"}
        paint = {(1, *key): bytes([1, 9, 8, 2])}
        stamped = skin["stamp_parts"](old, paint, groups)
        self.assertEqual(stamped[(2, *key)], stamped[(1, *key)])
        self.assertEqual(stamped[(4, *key)], b"keep")
        self.assertEqual(skin["stamp_parts"](old, {}, groups), {(4, *key): b"keep"})
        with self.assertRaisesRegex(ValueError, "overwrite"):
            sheet(faces, [1, 2], True)
        with self.assertRaisesRegex(ValueError, "existing"):
            sheet(faces, [7])

    def test_small_missing_island_rejected_even_when_sheet_overlaps(self):
        encode = skin["encode"]
        with patch.dict(encode.__globals__, EDGE=36):
            panel = {(i, j): (0, 1, (1, i, j, 0, 0), 0, 1)
                     for i in range(6) for j in range(6)}
            panel[0, 0] = (0, 1, (5, 0, 0, 0, 0), 0, 1)
            pixels = [(255, 116, 10)] * (108*72)
            for y in range(6):
                pixels[y*108:y*108+6] = [skin["grid"].KEY]*6
            with self.assertRaisesRegex(ValueError, "part 5"):
                encode([panel], 12, pixels, isolated=True)

    def test_bridge_only_crosses_nearby_unlocked_hull_and_keeps_quadrant_order(self):
        bridge = skin["bridge_to_root"]
        key = (2, 0, 0, 0, 0)
        root = (0, 0, 0, 0, 0)
        paint = {key: bytes([1, 9, 8, 2])}
        def overlap(distance, finish):
            front = (root, finish, (distance, 0, 0), (0, 1, 0), (0, 0, 1), (1, 0, 0))
            back = (key, 1, (0, 0, 0), *front[3:])
            return bridge([front, back], paint, {2})
        self.assertEqual(overlap(0.5, 1)[root], paint[key])
        self.assertEqual(overlap(2, 1), paint)
        self.assertEqual(overlap(0.5, -1), paint)
        self.assertNotIn(root, paint)

    def test_guides_are_available_before_art_and_preserve_recipe_order(self):
        faces = self.cube(0) + self.cube(1, 6)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"recipe.json"
            path.write_text(json.dumps([{"art": "torso.png", "parts": [0]},
                                        {"art": "side.png", "parts": [1]}]))
            skin["recipe_guides"](path, faces, path.parent)
            for name in ("01-torso.guide.png", "02-side.guide.png"):
                self.assertEqual(skin["grid"].check_canvas(path.parent/name, 3, 2), (2016, 1344))
            self.assertFalse((path.parent/"torso.png").exists())
            path.write_text(json.dumps([{"art": "torso.png", "parts": [0]},
                                        {"art": "01-torso.guide.png", "parts": [1]}]))
            with self.assertRaisesRegex(ValueError, "overwrite"):
                skin["recipe_guides"](path, faces, path.parent)

    def test_recipe_does_not_overwrite_repeated_instances_or_sources(self):
        faces = self.cube(1) + self.cube(2)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"recipe.json"
            art = Path(tmp)/"art.png"
            art.touch()
            steps = [{"art": art.name, "parts": [1], "repeat_matching": True},
                     {"art": art.name, "layers": [2]}]
            path.write_text(json.dumps(steps))
            with self.assertRaisesRegex(ValueError, "overwrite"):
                skin["bake_recipe"](path, faces, [])
            path.write_text(json.dumps(steps[:1]))
            with self.assertRaisesRegex(ValueError, "output"):
                skin["bake_recipe"](path, faces, [art.resolve()])

    def test_installed_strider_paint_repeats_limbs_but_skips_bare_joints(self):
        data = (Path(__file__).resolve().parents[1] /
                "data/asset-studio/strider/paint.bin").read_bytes()
        layers = {}
        for i in range(0, len(data), 9):
            layers.setdefault(data[i], []).append(data[i+1:i+9])
        for base in (1, 2, 5):
            for offset in (5, 10, 15):
                self.assertEqual(layers[base], layers[base+offset])
        for layer in (3, 4, 8, 9, 13, 14, 18, 19):
            self.assertNotIn(layer, layers)


if __name__ == "__main__":
    unittest.main()
