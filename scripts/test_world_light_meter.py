"""Meter orientation, paired chips, shade and obstruction detection."""
import unittest

import numpy as np

if __package__:
    from . import world_light_meter as meter
else:
    import world_light_meter as meter


def test_card():
    a = np.full((384, 640, 3), 10, dtype=np.uint8)
    for i, value in enumerate((55, 121, 190)):
        x0, x1 = 320 - (i+1)*48, 320 - i*48
        a[48:336, x0:x1] = value
        a[48:336, 640-x1:640-x0] = value - 11
        a[48:336, 784-x1:784-x0] = value - 14
    a[:192] //= 2
    return a


class TestLightMeter(unittest.TestCase):
    def test_path_lighting_is_explicit_and_keeps_the_same_camera(self):
        normal = meter.options(["--sweep"])
        check = meter.options(["--sweep", "--path-tracing"])
        self.assertFalse(normal.path_tracing)
        self.assertTrue(check.path_tracing)
        self.assertEqual(normal.centre, check.centre)
        self.assertEqual(meter.play_views(normal.centre), meter.play_views(check.centre))

    def test_linear_card_accepts_values_above_display_white(self):
        self.assertFalse(meter.options([]).linear)
        self.assertTrue(meter.options(["--linear", "--path-tracing"]).linear)
        # Uniform grey references across the entire range. World +X is on
        # the left in the overhead frame. The rightmost strip is debris.
        image = np.full((384, 640, 3), 2., np.float16)
        image[:, 320:464] = 4.
        image[:, 464:] = 8.
        result = meter.linear_card(image)
        self.assertEqual(len(result["rows"]), 6)
        self.assertEqual(result["max_gap_ev"], 2.)
        for row in result["rows"]:
            self.assertEqual(row["terrain"]["y"], 2.)
            self.assertEqual(row["mesh"]["y"], 4.)
            self.assertEqual(row["fragment"]["y"], 8.)
        scaled = meter.linear_card(image/1024.)
        self.assertEqual(scaled["max_gap_ev"], 2.)
        dark = np.ldexp(image, -25)
        self.assertEqual(dark.dtype, np.float16)
        self.assertGreater(dark.min(), 0.)
        self.assertEqual(meter.linear_card(dark)["max_gap_ev"], 2.)
        for bad in [0., -1., np.nan, np.inf]:
            image[:, 464:] = bad
            with self.assertRaises(ValueError):
                meter.linear_card(image)

    def test_sweep_uses_open_road_and_honours_explicit_site(self):
        self.assertEqual(meter.options([]).centre, (5660, 272, 3220))
        self.assertEqual(meter.options(["--sweep"]).centre, (6256, 272, 3250))
        custom = meter.options(["--sweep", "--centre", "10", "20", "30"])
        self.assertEqual(tuple(custom.centre), (10, 20, 30))
        self.assertIsNone(custom.max_gap)

    def test_peak_gap_includes_terrain_against_fragment(self):
        rows = meter.measure(test_card())
        self.assertEqual(meter.assessment(rows, 14)["warnings"], [])
        result = meter.assessment(rows, 13.99)
        self.assertEqual(result["max_gap"], 14.)
        self.assertEqual(result["worst_chip"][0], "lit")
        self.assertIn("luma gap", result["warnings"][0])

    def test_matched_regions_and_sign(self):
        rows = meter.measure(test_card())
        self.assertEqual(meter.inspect(rows), [])
        self.assertEqual(rows[1]["delta_y"], 11.)
        self.assertEqual(rows[1]["fragment_delta_y"], -3.)
        self.assertEqual(rows[3]["fragment"]["rgb"], [20]*3)
        self.assertEqual(rows[1]["mesh"]["rgb"], [110, 110, 110])
        self.assertEqual(rows[5]["terrain"]["y"], 95.)

    def test_projected_chips_on_a_rotated_and_foreshortened_card(self):
        # Look east with sin(elevation) = 0.6. +Z points right, +X points up.
        j, i = np.mgrid[:384, :640]
        x = (191.5-j) / 1.8
        z = (i-319.5) / 3.
        plate = np.full((384, 640, 3), 9, dtype=np.uint8)
        for k, grey in enumerate((55, 121, 190)):
            for pos, value in ((k*16+8, grey), (-8-k*16, grey-11), (-56-k*16, grey-14)):
                plate[(abs(x-pos) < 7) & (abs(z) < 48)] = value
        plate[:, 320:] //= 2
        centre = (1500, 20, 2000)
        camera = (1100, 320, 2000, *centre, 128, 40)
        rows = meter.measure(plate, camera, centre)
        self.assertEqual(meter.inspect(rows), [])
        for row, control in zip(rows, meter.measure(test_card())):
            for path in ("terrain", "mesh", "fragment"):
                self.assertEqual(row[path]["rgb"], control[path]["rgb"])
                self.assertGreater(row[path]["pixels"], 100)

    def test_camera_sweep_keeps_card_centred_and_has_enough_samples(self):
        centre = meter.SWEEP_CENTRE
        views = meter.play_views(centre)
        self.assertEqual(views["close"][:6], views["playarmy"][:6])
        self.assertEqual(views["pullback"][6:], views["playarmy"][6:])
        self.assertNotEqual(views["pullback"][:3], views["playarmy"][:3])
        image = np.zeros((720, 1280, 3), dtype=np.uint8)
        for camera in views.values():
            self.assertEqual(camera[3:6], centre)
            rows = meter.measure(image, camera, centre)
            for path in ("terrain", "mesh", "fragment"):
                self.assertTrue(all(row[path]["pixels"] >= 8 for row in rows))
        for height in (0., 40., 5000.):
            with self.assertRaises(ValueError):
                meter.measure(image, (*views["playhome"][:6], height, 40), centre)
        with self.assertRaises(ValueError):
            meter.measure(image, views["bench"])
        with self.assertRaises(ValueError):
            meter.measure(image, (5700, 272, 3221, *centre, 128, 40), centre)

    def test_missing_fragments(self):
        a = test_card()
        a[:, 464:] = 10
        issues = meter.inspect(meter.measure(a))
        self.assertTrue(issues and all("fragment" in msg for msg in issues))

    def test_invalid_rig(self):
        a = test_card()
        a[:192] = a[192:]
        issues = meter.inspect(meter.measure(a))
        self.assertTrue(any("light flag" in warning for warning in issues))
        a = test_card()
        a[:, ::2] = 0
        self.assertTrue(any("obstructed" in warning for warning in meter.inspect(meter.measure(a))))
        with self.assertRaises(ValueError):
            meter.measure(np.zeros((400, 200, 3)))
