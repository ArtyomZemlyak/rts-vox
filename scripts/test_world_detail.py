"""Local native terrain evidence, guards and malformed samples."""
import unittest
from unittest.mock import patch
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

if __package__:
    from . import world_detail as wd
else:
    import world_detail as wd


class WindowTests(unittest.TestCase):
    def setUp(self):
        self.box = 125, 232, 9, 7
        self.a = np.zeros((7, 9, 4), dtype="<u2")
        self.a[..., 0] = 270
        self.a[..., 1] = 1

    def encode(self, *box):
        return wd.HEADER.pack(b"RTSWIND1", 0xFF, *(box or self.box))+self.a.tobytes()

    def test_roundtrip_and_bounds(self):
        self.a[5, 3] = 289, 7, 318, 2
        k, grid = wd.decode(self.encode(), self.box)
        self.assertEqual(k, "00000000000000ff")
        self.assertTrue(np.array_equal(grid, self.a))
        for box in ((-1, 0, 3, 5), (1, 1, 0, 2), (0, 0, 2, 1_000_001),
                    (2**32-1, 0, 1, 1), (0, 0, 1, -2)):
            with self.assertRaises(ValueError):
                wd.validate(box)

    def test_wrong_window_unknown_flags_and_bad_sizes_rejected(self):
        raw = self.encode()
        self.a[0, 0, 3] = 4
        for bad in (b"\x00"*8+raw[8:], raw[:-1], raw+b"x", self.encode(),
                    wd.HEADER.pack(b"RTSWIND1", 0, 125, 232, 7, 9)+raw[32:]):
            with self.assertRaises(ValueError):
                wd.decode(bad, self.box)
        with self.assertRaises(ValueError):
            wd.quantify(self.a, self.a[1:], self.box)

    def test_elevation_signs_and_sampling_distances(self):
        self.a[4, 6, 2] = 287
        self.a[5, 4, 3] = 2
        b = self.a.copy()
        b[1, 2, 0] = 266
        b[2, 4, 0] = 292
        r = wd.quantify(self.a, b, self.box, [(126, 233, 1)])
        self.assertEqual([r[k] for k in ("changed", "height", "added_voxels",
                                        "removed_voxels", "minimum_dm", "maximum_dm")],
                         [2, 2, 22, 4, -4, 22])
        self.assertEqual(r["nearest_road_dm"], 3)
        self.assertAlmostEqual(r["nearest_water_dm"], 2**1.5, places=4)
        self.assertEqual(r["changed_bounds"], [127, 233, 130, 235])
        self.assertEqual(r["violations"], dict(road=0, water=0, rim=0, pins=1))
        with self.assertRaises(ValueError):
            wd.quantify(self.a, b, self.box, [(125, 232, 2)])

    def test_guard_flags_both_sides_and_corners_once(self):
        b = self.a.copy()
        b[0, 0, 2] = 282
        self.a[-1, -1, 3] = 2
        b[2, 1, 3] = 2
        self.a[3, 3, 2] = b[3, 3, 2] = 300
        b[3, 3, 1] = 6
        b[4, 3, 3] = 1
        for first, last in [(b, self.a), (self.a, b)]:
            r = wd.quantify(first, last, self.box)
            self.assertEqual(r["violations"], dict(road=2, water=2, pins=0, rim=2))
            self.assertEqual(r["changed"], 5)
            self.assertEqual(r["terrain"], 1)
            self.assertEqual(r["tree_cell"], 1)
            self.assertEqual(r["road_flag"], 2)
            self.assertEqual(r["nearest_water_dm"], 0)

    def test_absence_is_not_zero_distance(self):
        r = wd.quantify(self.a, self.a, self.box)
        self.assertIsNone(r["nearest_road_dm"])
        self.assertIsNone(r["changed_bounds"])
        self.assertEqual(r["changed"], 0)
        b = self.a.copy()
        b[3, 2, 0] += 1
        self.assertIsNone(wd.quantify(self.a, b, self.box)["nearest_water_dm"])

    def test_mutation_during_native_read_invalidates_evidence(self):
        with TemporaryDirectory() as work:
            exe, a, b = [Path(work)/name for name in ("sample", "a", "b")]
            for p in (exe, a, b):
                p.write_bytes(b"fixture")
            def change(*args):
                a.write_bytes(b"changed")
                return {}, self.a
            with patch.object(wd, "sample", side_effect=change):
                with self.assertRaisesRegex(ValueError, "changed"):
                    wd.review(a, b, self.box, sampler=exe)


if __name__ == "__main__":
    unittest.main()
