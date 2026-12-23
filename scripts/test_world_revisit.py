"""Camera return checks use the first frame and count changed pixels once."""
from pathlib import Path
import tempfile
import unittest

from PIL import Image

if __package__:
    from . import world_revisit as wr
else:
    import world_revisit as wr


class TestReturns(unittest.TestCase):
    def test_return_and_hold(self):
        names = ["dirt", "dirt", "wet", "dirt"]
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            for i, key in enumerate(wr.route(names)):
                shot = Image.new("RGB", (20, 10), (200, 200, 200))
                shot.putpixel((6, 6), [(220, 220, 220), (208, 208, 208),
                                       (0, 0, 0), (200, 211, 207)][i])
                shot.save(folder/f"{key}.png")
            report = wr.measure(names, folder, .004)
            self.assertEqual(list(report["grid"]), ["dirt", "wet"])
            first, last = report["pairs"]
            self.assertEqual(first["changed"], 0)
            self.assertTrue(first["hold"])
            self.assertFalse(last["hold"])
            self.assertEqual(last["first"], "00-dirt")
            self.assertEqual(last["changed"], 1)
            self.assertEqual(last["fraction_above_12"], 1/200)
            self.assertEqual(last["mean_rgb"], 42/600)
            self.assertEqual(report["failures"], ["03-dirt"])
            self.assertEqual(wr.measure(names, folder, .005)["failures"], [])

    def test_bad_comparisons(self):
        with tempfile.TemporaryDirectory() as d:
            a, b = Path(d)/"a.png", Path(d)/"b.png"
            Image.new("RGB", (10, 10)).save(a)
            Image.new("RGB", (10, 11)).save(b)
            with self.assertRaises(ValueError):
                wr.compare(a, b)
        for route in [[], ["wet"], ["wet", "dirt"], ["wet"]*65]:
            with self.assertRaises(ValueError):
                wr.route(route)
        with self.assertRaises(ValueError):
            wr.measure(wr.SEQUENCE, Path("."), float("nan"))
