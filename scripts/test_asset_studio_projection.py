import unittest

import asset_studio_projection as p
import asset_studio_rooms as rooms


class ProjectionTests(unittest.TestCase):
    def test_projection_rejects_an_oversized_span_before_byte_packing(self):
        for size in [(256, 1, 1), (1, 129, 2), (0, 5, 6)]:
            with self.assertRaisesRegex(ValueError, "invalid projection"):
                p.fit(size, bytes(size[0] * size[1] * size[2]), {}, "facets")

    def test_asymmetric_axes_and_flip(self):
        shape = (8, 9, 10)
        values = bytearray(720)
        values[3 + 8 * (5 + 9 * 7)] = 1
        x, y, z = p.rays(shape, values)
        self.assertEqual(x[3 * 10 + 7], [3])
        self.assertEqual(y[7 * 8 + 3], [5])
        self.assertEqual(z[3 * 8 + 3], [7])

    def test_ignore_unregistered_cutaway_and_reject_bad_colour(self):
        masks = {k: bytes([1]) * 64 for k in (*p.VIEWS, "section")}
        raw = {k: bytes([28]) * 384 + bytes([222]) * 384 for k in masks}
        dm = dict(masks, section=bytes(64))
        levels, registration = p.read_maps((8, 8, 8), masks, dm, raw)
        self.assertEqual(levels["section"], [-1] * 64)
        self.assertFalse(registration["section"]["accepted"])
        self.assertEqual(levels["top"][0], 28)
        raw["front"] = bytes([165, 20, 50]) * 256
        with self.assertRaisesRegex(ValueError, "front"):
            p.read_maps((8, 8, 8), masks, dm, raw)

    def test_preserve_all_three_orthographic_masks_and_contacts(self):
        size = (16, 16, 16)
        body = bytes([1]) * 4096
        depth = {
            k: [
                160 if 2 < i % 16 < 13 and 0 < i // 16 < 13 else 255 for i in range(256)
            ]
            for k in p.VIEWS
        }
        guide = bytes(int(i % 16 > 12 and i // 256 > 12) for i in range(4096))
        for mode in ("range", "facets", "fusion", "oblique"):
            result, stats = p.fit(size, body, depth, mode, True, "Wheels", guide)
            self.assertGreater(stats["removed"], 0)
            for view in p.rays(size, result):
                self.assertTrue(all(view))
            for i, v in enumerate(result):
                if i // 16 % 16 <= 9:
                    self.assertTrue(v)
            self.assertEqual(len(p.sections._label_components(*size, result)[1]), 1)
            self.assertEqual(
                result, p.fit(size, body, depth, mode, True, "Wheels", guide)[0]
            )

    def test_a_recession_cannot_delete_a_whole_plane(self):
        shape = (16, 16, 16)
        cube = bytes([1]) * 4096
        depth = {k: [160] * 256 for k in p.VIEWS}
        self.assertEqual(p.fit(shape, cube, depth, "range", True, "Wheels")[0], cube)

    def test_invalid_depth_is_not_extruded(self):
        size = (16, 16, 16)
        body = bytes(int(4 <= i % 16 < 12) for i in range(4096))
        levels = {k: [255] * 256 for k in p.VIEWS}
        result, stats = p.fit(size, body, levels, "range")
        self.assertFalse(stats["calibrated"])
        self.assertEqual(stats["views"]["front"]["outside"], 256)
        self.assertEqual(result, body)

    def test_bad_camera_and_absent_key(self):
        for camera in ([0, 0], [1, 2, 500, 0, 500, 900], [0, 0, 0, 0, 1000, 1000]):
            with self.assertRaises(ValueError):
                p.oblique((4, 4, 4), bytes([1]) * 64, [(1, 1, 1)] * 4096, 64, camera)

    def test_section_needs_horizontal_confirmation(self):
        size = (16, 20, 16)
        vol = bytes([17]) * 5120
        plans = [bytes([1]) * 256] * 4

        def carve(value):
            return rooms.refine(size, vol, plans, section_depth=[value] * 320)

        self.assertEqual(carve(240)[1]["section_removed"], 0)
        self.assertEqual(carve(-1)[1]["section_removed"], 0)
        v, report = carve(96)
        self.assertGreater(report["section_removed"], 0)
        self.assertEqual(sum(not c for c in v), report["removed"])
        with self.assertRaises(ValueError):
            rooms.refine(size, vol, [bytes(256)] * 4, section_depth=[60] * 320)
