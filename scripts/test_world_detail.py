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
        return wd.HEADER.pack(b"RTSWIND2", 0xFF, *(box or self.box))+self.a.tobytes()

    def test_opposite_uses_paired_integer_columns_and_signed_heights(self):
        sums = 1023,1576
        self.assertEqual(wd.opposite_box(self.box, sums), (890,1338,9,7))
        self.a[6,1,0] = 123
        self.a[0,8,0] = 491
        b = self.a[::-1,::-1].copy()
        b[4,5,1:] = 7,200,1  # Other channels have independent protections.
        q = wd.compare_heights(self.a, b, self.box, sums)
        self.assertEqual((q["mismatched"],q["worst_pair"]), (0,None))
        b[0,7,0] = 65000
        q = wd.compare_heights(self.a, b, self.box, sums)
        self.assertEqual((q["mismatched"],q["maximum_dm"]), (1,64877))
        self.assertEqual(q["worst_pair"], [126,238,897,1338])
        with self.assertRaises(ValueError):
            wd.opposite_box(self.box,(132,1576))
        with self.assertRaises(ValueError):
            wd.compare_heights(self.a,b[1:],self.box,sums)

    def test_opposite_compares_final_surface_and_rejects_mixed_inputs(self):
        with TemporaryDirectory() as work:
            exe, a, b = [Path(work)/name for name in ("sample", "a", "b")]
            for p in (exe,a,b):
                p.write_bytes(b"fixture")
            initial = self.a.copy()
            initial[1,1,0] += 9
            other = self.a.copy()
            other[2,5,0] -= 3
            results = [({"terrain_key":"aa"},initial),({"terrain_key":"bb"},self.a),
                       ({"terrain_key":"bb"},other)]
            with patch.object(wd,"sample",side_effect=results) as sample:
                report = wd.review(a,b,self.box,sampler=exe,opposite_height=(1023,1576))
                self.assertEqual(report["changes"]["violations"]["opposite_height"],1)
                self.assertEqual(report["opposite_height"]["maximum_dm"],3)
                self.assertEqual(sample.call_args.args[:2],(b.resolve(),(890,1338,9,7)))
            results[-1] = ({"terrain_key":"stale"},other)
            with patch.object(wd,"sample",side_effect=results):
                with self.assertRaisesRegex(ValueError,"Different maps"):
                    wd.review(a,b,self.box,sampler=exe,opposite_height=(1023,1576))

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
                    wd.HEADER.pack(b"RTSWIND2", 0, 125, 232, 7, 9)+raw[32:]):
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

    def test_root_pin_checks_the_exact_trunk_and_still_guards_water_roads_and_material(self):
        pin = (129, 235, 1)
        b = self.a.copy()
        b[1:6, 2:7, 3] = 1
        b[1, 2, 3] = 5
        for first, last in ((self.a, b), (b, self.a)):
            r = wd.quantify(first, last, self.box, [pin], [pin])
            tile, root = r["protected"]
            self.assertEqual((tile["changed"], root["changed"], root["tree_cells"]), (5, 0, 5))
            self.assertEqual(r["roots_added"], int(first is self.a))
            self.assertEqual(r["roots_removed"], int(last is self.a))
        for channel, value in ((0, 269), (1, 2), (2, 271), (3, 5), (3, 3)):
            c = b.copy()
            c[3, 4, channel] = value
            r = wd.quantify(self.a, c, self.box, root_pins=[pin])
            self.assertEqual(r["violations"]["pins"], 1)
        self.a[0, 0, 3] = 5
        wd.decode(self.encode(), self.box)
        self.a[0, 0, 3] = 8
        with self.assertRaises(ValueError):
            wd.decode(self.encode(), self.box)

    def test_absence_is_not_zero_distance(self):
        r = wd.quantify(self.a, self.a, self.box)
        self.assertIsNone(r["nearest_road_dm"])
        self.assertIsNone(r["changed_bounds"])
        self.assertEqual(r["changed"], 0)
        b = self.a.copy()
        b[3, 2, 0] += 1
        self.assertIsNone(wd.quantify(self.a, b, self.box)["nearest_water_dm"])

    def test_stitched_region_checks_internal_edges_and_all_protected_discs(self):
        x,z,w,d = self.box
        b = self.a.copy()
        b[3:5,3,0] += 5
        def part(scene, box, exe):
            start = box[1]-z
            return {"terrain_key":"aa","window_sha256":"test"}, b[start:start+box[3]]
        with patch.object(wd, "MAX_COLUMNS", 36), patch.object(wd, "sample", side_effect=part):
            info, result = wd.sample_region(None,self.box,None)
            self.assertEqual([p["box"] for p in info["strips"]], [[x,z,w,4],[x,z+4,w,3]])
            self.assertTrue(np.array_equal(result,b))
            audit = wd.quantify(self.a,result,self.box,[(x+3,z+3,1)])
            self.assertEqual(audit["violations"]["pins"],2)
            self.assertEqual(audit["violations"]["rim"],0)
            self.assertEqual(audit["added_voxels"],10)
            with self.assertRaises(ValueError):
                wd.sample_region(None,(x,z,w,9),None)

    def test_stitched_samples_must_come_from_the_same_surface(self):
        parts = [({"terrain_key":"a"},self.a[:4]),({"terrain_key":"b"},self.a[4:])]
        with patch.object(wd, "MAX_COLUMNS", 36), patch.object(wd, "sample", side_effect=parts):
            with self.assertRaisesRegex(ValueError,"key changed"):
                wd.sample_region(None,self.box,None)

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
