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
    def test_matched_regions_and_sign(self):
        rows = meter.measure(test_card())
        self.assertEqual(meter.inspect(rows), [])
        self.assertEqual(rows[1]["delta_y"], 11.)
        self.assertEqual(rows[1]["fragment_delta_y"], -3.)
        self.assertEqual(rows[3]["fragment"]["rgb"], [20]*3)
        self.assertEqual(rows[1]["mesh"]["rgb"], [110, 110, 110])
        self.assertEqual(rows[5]["terrain"]["y"], 95.)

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
