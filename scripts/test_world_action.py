"""Previous-frame bias on matched ticks, including one-frame flashes."""
import unittest
from unittest.mock import patch

import numpy as np
if __package__:
    from . import world_action as action
else:
    import world_action as action


class CombatTest(unittest.TestCase):
    def test_equal_block_footprint_and_margins(self):
        image = np.arange(32*48, dtype="f").reshape(32, 48)
        big = np.repeat(np.repeat(image, 2, axis=0), 2, axis=1)
        np.testing.assert_array_equal(action.blocks(image, 4), action.blocks(big, 8))
        for bad in (0, 3):
            with self.assertRaises(ValueError):
                action.blocks(image, bad)

    def test_delayed_flash_amid_stable_background(self):
        old = np.zeros(7)
        new = np.array([0, 0, 1, 21, 24, 25, 122])
        history = action.transitions(old, new, old)
        no_history = action.transitions(new, new, old)
        self.assertEqual(history["changing"], 2)
        self.assertEqual(history["stable"], 3)
        self.assertEqual(history["previous_preferred"], 2)
        self.assertEqual(no_history["previous_preferred"], 0)
        self.assertEqual(history["changing_error"], 147)
        self.assertEqual(history["stable_error"], 1)
        with self.assertRaises(ValueError):
            action.transitions(old[1:], new, old)

    def test_weight_by_block_count_and_exclude_ties(self):
        old = np.zeros(3)
        new = old+100
        tie = action.transitions(old+49, new, old)
        lag = action.transitions(old, np.array([100, 1, 0]), old)
        report = action.aggregate([lag, tie])
        self.assertEqual(report["earlier_share"], .25)
        self.assertEqual(report["changing_mae"], 63.25)
        self.assertEqual(report["stable_mae"], .5)
        self.assertIsNone(action.aggregate([tie])["stable_mae"])
        with self.assertRaises(ValueError):
            action.aggregate([])

    def test_accept_only_identical_timelines(self):
        with patch.object(action.review, "validate_clip", side_effect=[{"count": 7}, {"count": 6}]):
            with self.assertRaisesRegex(ValueError, "timelines"):
                action.inspect({"high": 1, "spatial": 2}, {})


if __name__ == "__main__":
    unittest.main()
