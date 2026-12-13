import runpy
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


if __name__ == "__main__":
    unittest.main()
