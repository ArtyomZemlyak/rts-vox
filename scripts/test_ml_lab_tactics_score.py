import json
from contextlib import nullcontext
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from ml_lab_looplab_tactics import sampled_seeds
from ml_lab_tactics_score import family_summary, score, score_group, validation_progress


def pair(family, seed, candidate, rules=0.5):
    return {
        "case": [seed, family],
        "candidate": {"points": candidate, "chosen_tactics": {1: 2}},
        "rules": {"points": rules},
    }


class TacticalScoringTests(unittest.TestCase):
    def test_scoring_reuses_only_sides_that_choose_rules_until_the_end(self):
        class Worker:
            starts = 0

            def call(self, command):
                if command.startswith("RESET"):
                    self.window = 0
                    return dict(arena="close_tanks", units=[10, 10], horizon=160,
                                observations=[[0], [1]])
                if command == "START 0 0":
                    self.starts += 1
                    return {}
                if command == "OBSERVE":
                    return {"observations": [[2], [3]]}
                if command.startswith("DECIDE"):
                    self.red_switched = command.endswith(" 1")
                    return {}
                if command.startswith("ADVANCE"):
                    self.window += 1
                    if self.window == 1:
                        return dict(done=False, ready=True)
                    return dict(done=True, win=-1 if self.red_switched else 1,
                                score=-2 if self.red_switched else 2, end_hash=7 if self.red_switched else 6)
                raise AssertionError(command)

        class Policy:
            def actions(self, observations):
                return [int(observations[0] == [0.75])]

        worker = Worker()
        with patch("ml_lab_tactics_score.open_worker", return_value=nullcontext(worker)):
            blue, red = score_group(None, [], 80, 4, Policy(), [(2, "tanks10", "close", 0)], {}, None)
        self.assertEqual(worker.starts, 2)
        self.assertEqual(blue["candidate"], blue["rules"])
        self.assertEqual(blue["candidate"]["chosen_tactics"], {0: 2})
        self.assertEqual(red["candidate"]["chosen_tactics"], {0: 1, 1: 1})
        self.assertEqual((red["rules"]["points"], red["candidate"]["points"]), (0, 1))
        self.assertEqual((red["rules"]["end_hash"], red["candidate"]["end_hash"]), (6, 7))

    def test_validation_counts_identify_the_attempt_without_publishing_a_score(self):
        with TemporaryDirectory() as directory:
            workspace = Path(directory)
            progress = workspace / "looplab-score-progress.json"
            self.assertIsNone(validation_progress(workspace, 24))
            self.assertFalse(progress.exists())
            (workspace / ".looplab-metrics-attempt.json").write_text('{"attempt":3}', encoding="utf-8")
            publish = validation_progress(workspace, 24)
            self.assertEqual(json.loads(progress.read_text(encoding="utf-8")), dict(attempt=3, done=0, total=24))
            publish(1)
            publish(1)
            self.assertEqual(json.loads(progress.read_text(encoding="utf-8")), dict(attempt=3, done=2, total=24))

    def test_worst_family_preserves_a_regression_hidden_by_the_mean(self):
        pairs = [pair("open", seed, 1) for seed in range(3)] + [pair("tanks10", 0, 0)]
        mean = family_summary(pairs, "mean", False)
        floor = family_summary(pairs, "worst-family", False)
        self.assertEqual(mean["metric"], 0.25)
        self.assertEqual(floor["metric"], -0.5)
        self.assertEqual(floor["weakest_families"], ["tanks10"])
        self.assertNotIn("all_families_improved_on_holdout", floor)
        self.assertEqual(floor["candidate_tactic_counts"], {1: 8})

    def test_holdout_treats_both_sides_of_each_seed_as_one_trial(self):
        pairs = [pair(family, seed, 1 if seed < 7 or family == "open" else 0.5)
                 for family in ("open", "tanks10") for seed in range(8) for _ in range(4)]
        result = family_summary(pairs, "worst-family", True)
        tank_evidence = result["family_evidence"]["tanks10"]
        self.assertEqual(tank_evidence["seed_banks"], 8)
        self.assertEqual(tank_evidence["paired_fights"], 32)
        self.assertEqual(tank_evidence["tied_banks"], 1)
        self.assertEqual(result["all_families_one_sided_p"], 9 / 256)
        self.assertTrue(result["all_families_improved_on_holdout"])
        fewer = [row for row in pairs if row["case"][0] < 4]
        self.assertFalse(family_summary(fewer, "worst-family", True)["all_families_improved_on_holdout"])

    def test_holdout_draws_do_not_prove_improvement(self):
        pairs = [pair("shield", seed, points) for seed in range(8) for points in (0, 1)]
        result = family_summary(pairs, "worst-family", True)
        self.assertEqual(result["family_evidence"]["shield"]["tied_banks"], 8)
        self.assertEqual(result["all_families_one_sided_p"], 1.0)
        self.assertFalse(result["all_families_improved_on_holdout"])

    def test_sampled_seeds_are_repeatable_unique_and_outside_occupied_ranges(self):
        unchecked = sampled_seeds(917, 5, ())
        occupied = [(unchecked[0], unchecked[0] + 1)]
        checked = sampled_seeds(917, 4, occupied)
        self.assertEqual(checked, unchecked[1:])
        self.assertEqual(len(set(checked)), 4)

    def test_final_scorer_requires_the_policy_from_its_declared_workspace(self):
        with TemporaryDirectory() as directory:
            workspace = Path(directory).resolve()
            other = workspace / "other.json"
            other.write_text("{}", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "declared policy"):
                score({"fixed_subject": "ml-run/policy.json"}, other, workspace)
