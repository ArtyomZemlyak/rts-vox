import tempfile
import unittest
from pathlib import Path

from ml_lab_breadth_score import SUBJECT, load_weights, score_results
from train_contact_breadth import TICK_PRICE


class BreadthScoreTests(unittest.TestCase):
    def test_reads_native_weights_on_windows_and_posix(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Path(temporary).resolve()
            subject = workspace / SUBJECT
            subject.parent.mkdir()
            for newline in (b"\r\n", b"\n", b""):
                with self.subTest(newline=newline):
                    payload = b"-500000,2,0,3,-4,5,1000000" + newline
                    subject.write_bytes(payload)
                    self.assertEqual(load_weights(subject, workspace), (payload, (-500000, 2, 0, 3, -4, 5, 1000000)))
            for invalid in (b"0,0,0,0,0,0,1000001\n", b"0,0,0,0,0,0\n", b"0,0,0,0,0,0,0\n888888\n"):
                subject.write_bytes(invalid)
                with self.assertRaises(ValueError):
                    load_weights(subject, workspace)

    def test_worst_family_points_include_actual_forecast_cost(self):
        rows = [
            dict(family="tanks10", model=dict(outcome=1, ticks=800), confidence=dict(outcome=0, ticks=400)),
            dict(family="ridge", model=dict(outcome=-1, ticks=400), confidence=dict(outcome=0, ticks=800)),
        ]
        result = score_results(rows, ("tanks10", "ridge"))
        self.assertAlmostEqual(result["metric"], -.5 + 400 * TICK_PRICE)
        self.assertEqual(result["by_family"]["tanks10"]["point_delta"], .5)
        self.assertEqual(result["by_family"]["ridge"]["point_delta"], -.5)
