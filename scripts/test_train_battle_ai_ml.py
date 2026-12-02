import csv
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import train_battle_ai_ml as trainer


class StockPromotionTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repo = Path(temporary.name)
        self.stock = self.repo / trainer.STOCK_MODEL
        self.stock.parent.mkdir()
        self.stock.write_bytes(b"old stock")
        self.candidate = self.repo / "candidate.ron"
        self.candidate.write_bytes(b"new candidate")
        self.worker = self.repo / "worker"

    def benchmark(self, candidate, stock, *, stock_arena="holdout", fail=False):
        called = []

        def run(command, *, cwd, check):
            self.assertEqual(self.stock.read_bytes(), b"old stock")
            self.assertEqual((cwd, check, command[:2]), (self.repo, True, [str(self.worker), "--benchmark"]))
            model, report = map(Path, command[2:])
            called.append(model.read_bytes())
            if model.name == "stock.ron" and fail:
                raise subprocess.CalledProcessError(1, command)
            is_candidate = model.name == "candidate.ron"
            outcomes = candidate if is_candidate else stock
            arena = "holdout" if is_candidate else stock_arena
            with report.open("w", encoding="utf-8", newline="") as stream:
                rows = csv.writer(stream)
                rows.writerow(("split", "arena", "side", "win", "score"))
                rows.writerow(("TRAIN", "train", "Allied", 1 if is_candidate else -1, 200))
                for side, outcome in zip(("Allied", "Enemy"), outcomes):
                    rows.writerow(("HOLDOUT", arena, side, outcome, 0))

        return mock.patch.object(trainer.subprocess, "run", side_effect=run), called

    def test_candidate_checkpoints_cannot_target_stock_or_a_hardlink_alias(self):
        alias = self.repo / "alias.ron"
        alias.hardlink_to(self.stock)
        for requested in (trainer.STOCK_MODEL, alias):
            with self.assertRaisesRegex(ValueError, "Stock is reserved"):
                trainer.candidate_output(self.repo, requested, promote=False)
            self.assertEqual(
                trainer.candidate_output(self.repo, requested, promote=True),
                self.repo / trainer.DEFAULT_CANDIDATE,
            )

    def test_equal_or_better_holdout_promotes_only_after_both_benchmarks(self):
        for outcomes in ((1, -1), (1, 0)):
            self.stock.write_bytes(b"old stock")
            benchmark, called = self.benchmark(outcomes, (0, 0))
            with benchmark:
                trainer.promote_to_stock(self.worker, self.repo, self.candidate, False)
            self.assertEqual(called, [b"new candidate", b"old stock"])
            self.assertEqual(self.stock.read_bytes(), b"new candidate")

    def test_lower_holdout_requires_the_explicit_override(self):
        benchmark, _ = self.benchmark((-1, 0), (0, 0))
        with benchmark:
            with self.assertRaisesRegex(RuntimeError, "Holdout regression"):
                trainer.promote_to_stock(self.worker, self.repo, self.candidate, False)
            self.assertEqual(self.stock.read_bytes(), b"old stock")
            trainer.promote_to_stock(self.worker, self.repo, self.candidate, True)
        self.assertEqual(self.stock.read_bytes(), b"new candidate")

    def test_override_still_requires_complete_comparable_holdout(self):
        for outcomes, arena, fail, error in (
            ((), "holdout", False, ValueError),
            ((1,), "holdout", False, ValueError),
            ((1, 1), "different", False, RuntimeError),
            ((1, 1), "holdout", True, subprocess.CalledProcessError),
        ):
            benchmark, _ = self.benchmark(outcomes, (0, 0), stock_arena=arena, fail=fail)
            with benchmark, self.assertRaises(error):
                trainer.promote_to_stock(self.worker, self.repo, self.candidate, True)
            self.assertEqual(self.stock.read_bytes(), b"old stock")
            self.assertEqual(list(self.stock.parent.iterdir()), [self.stock])
