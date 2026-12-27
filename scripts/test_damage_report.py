"""Exercise the controls without booting a world or opening a GPU device."""
import csv
import json
from pathlib import Path
import tempfile
import unittest

if __package__:
    from . import damage_report as report
else:
    import damage_report as report


def create_trial(root, key, loss):
    root.mkdir()
    (root / "start.bin").write_bytes(b"fixture")
    (root / "verified.txt").write_text(
        f"case {key.title()}\nrate 20\nstart 1111111111111111\n"
        "frame 45 2222222222222222\nfinal 365 3333333333333333\n", encoding="utf-8")
    fields = ("tick", "x_q32", "y_q32", "z_q32", "speed_q32", "arrival_dm",
              "partial", "searching", "destination_dm")
    with (root / "ticks.csv").open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(fields)
        for t in range(366):
            z = 3590 + max(t - 45, 0)
            writer.writerow([t, 5400 << 32, 272 << 32, z << 32, 1 << 32, 4,
                             0, 0, "" if t <= 45 else "5400/3990"])
    with (root / "ground.csv").open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["tick", "x_dm", "z_dm", "surface_dm"])
        for t in (0, 45):
            for z in range(3810, 4141, 5):
                for i in [-55, -35, -16, 0, 16, 35, 55]:
                    writer.writerow([t, 5400 + i, z, 272 - (loss if t and z == 3920 and i == 0 else 0)])
    with (root / "surface.csv").open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["tick", "z_dm", *range(5336, 5464)])
        for tick in (0, 1, 45):
            for z in range(3856, 3984):
                heights = [272] * 128
                if tick and z == 3920:
                    heights[64] -= loss
                writer.writerow([tick, z, *heights])
    return root


class DamageReportTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.cases = [create_trial(self.root / k, k, v)
                      for k, v in (("open", 0), ("blast", 3), ("annihilation", 23))]

    def change(self, idx, file, before, after):
        path = self.cases[idx] / file
        content = path.read_text()
        self.assertIn(before, content)
        path.write_text(content.replace(before, after, 1))

    def test_times_and_units(self):
        html = report.report(self.cases)
        runs = json.JSONDecoder().raw_decode(html.split("const raw=", 1)[1])[0]
        self.assertEqual(len(runs[0]["trace"]), 321)
        self.assertEqual(runs[0]["trace"][0][:4], [540, 27.2, 359, .1])
        self.assertEqual(runs[0]["radius"], .4)
        self.assertEqual(runs[2]["after"][22][3], 249)
        self.assertEqual(runs[2]["maps"][1][64 * 128 + 64], 23)
        self.assertNotIn("DATA_HERE", html)

    def test_bad_case_missing_order_or_truncated_telemetry(self):
        with self.assertRaisesRegex(ValueError, "wrong case"):
            report.report(self.cases[::-1])
        self.change(0, "ticks.csv", "5400/3990", "5400/3991")
        self.change(1, "verified.txt", "365 ", "")
        self.change(2, "ticks.csv", "\n364,", "\n363,")
        for idx, key in enumerate(("open", "blast", "annihilation")):
            with self.assertRaises(ValueError):
                report.load_trial(self.cases[idx], key)

    def test_control_transects_and_patches_must_match(self):
        self.change(2, "surface.csv", "45,3920,272", "45,3920,270")
        self.change(1, "ground.csv", "45,5400,3920,269", "45,5400,3920,270")
        self.change(0, "surface.csv", "0,3856,272", "0,3857,272")
        for idx, key in enumerate(("open", "blast")):
            with self.assertRaises(ValueError):
                report.load_trial(self.cases[idx], key)
        # Also compare a column not covered by the seven transects.
        complete = create_trial(self.root / "again", "open", 0)
        baseline = create_trial(self.root / "normal", "blast", 3)
        self.change(2, "surface.csv", "0,3856,272", "0,3856,273")
        with self.assertRaisesRegex(ValueError, "unequal native ground"):
            report.report([complete, baseline, self.cases[2]])


if __name__ == "__main__":
    unittest.main()
