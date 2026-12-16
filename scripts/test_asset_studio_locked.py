import unittest
from itertools import product
from unittest.mock import patch

import asset_studio_locked as locked


class RegistrationTests(unittest.TestCase):
    def build_locked(self, cuts="", bearings=()):
        n = 11
        full = bytes([1]) * (n * n)
        masks = {key: full for key in locked.image.VIEWS}
        masks["section"] = bytes(
            not (2 <= x <= 8 and 2 <= y <= 8)
            for y in range(n) for x in range(n)
        )
        raw = {key: bytes([160, 170, 190]) * (4 * n * n) for key in masks}

        def read_layers(*args, air):
            # One independent void by the ceiling, far from the hub.
            sample = bytes(int(2 <= x <= 8 and 1 <= z <= 3)
                           for z in range(n) for x in range(n))
            air.extend([bytes(n * n)] * 3 + [sample])
            return [bytes(n * n)] * 4, {}

        with patch.object(locked.image, "read_sheet", return_value=(None, masks, raw, None)), \
             patch.object(locked.image, "read_layers", side_effect=read_layers):
            return locked.transfer(
                (n, n, n), product(range(n), repeat=3), cuts, None, None, None,
                bearings=bearings,
            )

    def test_longitudinal_carve_keeps_a_path_to_the_inner_core_and_pin(self):
        pin = (3, 5, 6)
        volume, fuel, _, stats = self.build_locked(bearings=[pin])
        occupied = bytearray(map(bool, volume))
        self.assertEqual(len(locked.sections._label_components(11, 11, 11, occupied)[1]), 1)
        self.assertGreater(stats["longitudinal"], 0)
        self.assertGreater(stats["plan_voids"], 0)
        self.assertTrue(volume[pin[0] + 11 * (pin[1] + 11 * pin[2])])
        self.assertEqual(sum((c & 15) == locked.raster.CORE for c in volume), 8)
        x, y, z = fuel
        self.assertEqual(volume[x + 11 * (y + 11 * z)] & 15, locked.raster.ENGINE)

    def test_rejects_non_hex_or_signed_shape_indices(self):
        for text in ("-00011", "-ffff1", "+00111", " 00111", "0x0111", "0_0111"):
            with self.subTest(text=text), self.assertRaisesRegex(ValueError, "record"):
                self.build_locked(cuts=text)

    def test_enclosed_colour_key_does_not_move_outline(self):
        full = bytes([1] * 25)
        inside = bytearray(full)
        inside[12] = 0
        self.assertEqual(locked.image._outline_overlap(full, inside, 5, 5), 1.0)
        inside[2] = inside[7] = 0
        self.assertLess(locked.image._outline_overlap(full, inside, 5, 5), 0.90)

    def test_contour_transfer_preserves_separate_bands(self):
        red, blue, blank = b"\xe0\x20\x20", b"\x10\x20\xf0", bytes([255, 0, 255])
        data = (red * 8 + blank * 8 + blue * 8) * 2
        src = [1] * 4 + [0] * 4 + [1] * 4
        dst = [1] * 5 + [0] * 2 + [1] * 5
        panel, score = locked.register_contours(data, src, 12, 1, dst)
        self.assertEqual(score, 1)
        self.assertEqual(panel[:30], red * 10)
        self.assertEqual(panel[-30:], blue * 10)
        with self.assertRaises(ValueError):
            locked.register_contours(data, src, 12, 1, [1 - x for x in src])

    def test_hinge_roles_keep_occupancy_and_finish(self):
        size = (24, 8, 8)
        source = bytes([0xF1] * 24 * 8 * 8)
        output, anchor = locked.raster.front_roles(size, source, 2)
        self.assertGreaterEqual(anchor[0], 14)
        self.assertTrue(all(c >> 4 == 15 for c in output))
        self.assertTrue(all(c == 0xF1 for i, c in enumerate(output) if i % 24 < 12))
        self.assertTrue(any(c & 15 == locked.raster.CORE for c in output))

    def test_fill_only_missing_samples_in_two_by_two_blocks(self):
        pixel = b"\x20\x80\x91"
        empty = bytes([255, 0, 255])
        data = (pixel * 8 + empty * 2) * 2
        panel, score = locked.register(data, [1] * 4 + [0], 5, 1, [1] * 5)
        self.assertEqual(score, 0.8)
        self.assertEqual(panel, pixel * 20)

    def test_no_wrap_across_scanline(self):
        red, blue, blank = b"\xee\x00\x00", b"\x00\x00\xee", bytes([255, 0, 255])
        raw = (blue * 2 + red * 2) * 2 + (blue * 2 + blank * 2) * 2 + (blue * 4) * 2
        panel, _ = locked.register(raw, [1, 1, 1, 0, 1, 1], 2, 3, [1] * 6)
        self.assertEqual(panel[30:36], red * 2)

    def test_mismatch_and_incomplete_masks_fail(self):
        for mask in ([1, 1, 0, 0], [1, 1], [0] * 4):
            with self.assertRaises(ValueError):
                locked.register(bytes(48), mask, 2, 2, [1] * 4)

    def test_outside_air_protects_tunnel_and_not_sealed_interior(self):
        import itertools

        size = (7, 7, 7)
        cells = set(itertools.product(range(7), repeat=3))
        cells.difference_update((x, 3, 3) for x in range(7))
        shell = locked.skin_of(size, cells)
        self.assertTrue(shell[3 + 7 * (3 + 7 * 2)])
        self.assertFalse(shell[3 + 7 * (3 + 7 * 1)])
        self.assertFalse(shell[3 + 7 * (3 + 7 * 3)])
        with self.assertRaises(ValueError):
            locked.occupancy(size, {(-1, 1, 0)})
