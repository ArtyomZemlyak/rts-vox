"""Live match telemetry remains readable with both worker protocols."""
import unittest

from train_battle_ai_ml import watch_sample_label


class WatchSampleTests(unittest.TestCase):
    def test_candidate_outcome_and_score_are_published(self):
        ordinal, label = watch_sample_label("WATCH_SAMPLE\t10\t1\t0\topen\tAllied\t1\t68.045", 3, ["Rules"])
        self.assertEqual(ordinal, 10)
        self.assertIn("g0003-0002", label)
        self.assertIn("победа · очки +68.0", label)

    def test_legacy_sample_without_score(self):
        ordinal, label = watch_sample_label("WATCH_SAMPLE\t1\t0\t0\topen\tEnemy\t0", 0, ["Rules"])
        self.assertEqual(ordinal, 1)
        self.assertIn("ничья", label)
        self.assertNotIn("очки", label)
