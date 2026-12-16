import unittest
from unittest.mock import patch

import asset_studio_rooms as rooms


class RoomTests(unittest.TestCase):
    def test_packed_records_have_the_same_alphabet_and_order_as_the_engine(self):
        volume = bytes([17]) * 12**3
        planes = [bytes([1]) * 144] * 4
        for field, texts in (
            ("cuts", ["-00011", "-00411", "+00111", " 00111", "0x0111", "0_0111",
                      "000106", "000101000101", "000111000101"]),
            ("micro", ["-004101111", "-ffff01111", "0000061111", "0000031110", "000003111-"]),
        ):
            for text in texts:
                with self.subTest(field=field, text=text), self.assertRaisesRegex(ValueError, "record"):
                    rooms.refine((12, 12, 12), volume, planes, **{field: text})

    def test_internal_space_only(self):
        size = (9, 9, 9)
        v = bytearray([17]) * 729
        for z in range(2, 7):
            for y in range(2, 7):
                for x in range(2, 7):
                    v[x + 9 * (y + 9 * z)] = 0
        self.assertEqual(
            rooms.measure(size, v),
            {"closed": 125, "largest": 125, "regions": 1, "clear3": 27, "clear5": 1},
        )
        for x in (0, 1):
            v[x + 9 * (4 + 9 * 4)] = 0
        self.assertEqual(rooms.measure(size, v)["closed"], 0)

    def test_import_keeps_roles_cuts_surface_and_previous_air(self):
        size = (24, 24, 24)
        v = bytearray([17]) * 24**3
        i = 7 + 24 * (8 + 24 * 6)
        v[i] = 0x82
        v[i + 1] = 0
        v[i + 2] = 0xF1
        v[i + 3 + 24] = 0
        plane = bytes([1]) * 576
        modified, stats = rooms.refine(
            size,
            v,
            [plane] * 4,
            cuts=f"{i + 3:05x}2",
            micro=f"{i + 2:05x}0ffff",
            mobility="Joint",
        )
        self.assertTrue(stats["clear3"] > 0)
        self.assertEqual(stats["closed"], stats["removed"] + 2)
        for j in [i, i + 1, i + 2, i + 3, i + 3 - 24, i + 3 + 24]:
            self.assertEqual(v[j], modified[j])
        for j, c in enumerate(modified):
            x, y, z = j % 24, j // 24 % 24, j // 576
            if (
                min(x, y, z) == 0
                or max(x, y, z) == 23
                or abs(x - 12) <= 2
                or y % 6 == 0
            ):
                self.assertEqual(c, v[j])

    def test_two_voxel_slit_only_in_direct_and_decks(self):
        planes = [bytes(int(4 <= i % 24 <= 5) for i in range(576))] * 4
        args = ((24, 24, 24), bytes([17]) * 24**3, planes)
        for mode in ("direct", "decks"):
            self.assertGreater(rooms.refine(*args, method=mode)[1]["removed"], 0)
        with self.assertRaisesRegex(ValueError, "no connected room solution"):
            rooms.refine(*args)

    def test_non_binary_and_missing_masks(self):
        for planes in [[bytes(64)] * 3, [bytes([255]) * 64] * 4, [bytes(63)] * 4]:
            with self.assertRaises(ValueError):
                rooms.refine((8, 8, 8), bytes([17]) * 512, planes)

    def guide(self, colour=(0, 255, 255), duplicate=False, top=bytes([1]) * 64):
        pixels = [(255, 0, 255)] * 96**2
        for k in range(4):
            left = 8 + 48 * (k % 2)
            offset = 8 + 48 * (k // 2)
            for x in range(32):
                for z in range(32):
                    cyan = 4 <= x < 12 + 4 * (0 if duplicate else k) and 4 <= z < 24
                    pixels[left + x + 96 * (offset + z)] = (
                        colour if cyan else (255, 255, 255)
                    )
        with patch.object(rooms.image, "EDGE", 96):
            return rooms.read_rooms(None, lambda *_: pixels, (8, 8, 8), top)

    def test_distinct_cyan_votes(self):
        result, counts = self.guide()
        self.assertEqual([sum(m) for m in result], [10, 15, 20, 25])
        self.assertEqual([m["iou"] for m in counts], [1] * 4)

    def test_reject_dark_paint_duplicate_and_wrong_roof(self):
        for changes in [
            {"colour": (0, 12, 25)},
            {"duplicate": True},
            {"top": bytes([1]) * 31 + bytes(33)},
        ]:
            with self.assertRaises(ValueError):
                self.guide(**changes)
