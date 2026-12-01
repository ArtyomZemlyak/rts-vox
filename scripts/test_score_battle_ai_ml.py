import unittest

from score_battle_ai_ml import PROCEDURAL_FAMILIES, summarize, verify_families


def match(arena, side, outcome, utility=0):
    return {"split": "TRAIN", "arena": arena, "side": side, "win": outcome, "score": utility}


class ScoreBattleAiTest(unittest.TestCase):
    def test_worst_pair_takes_priority_over_total_wins(self):
        sides = ("Allied", "Enemy")
        specialist = [match(arena, side, 1) for arena in ("ridge", "shield") for side in sides]
        specialist += [match("crossing", side, -1) for side in sides]
        robust = [match(arena, side, 0) for arena in ("ridge", "shield", "crossing") for side in sides]
        specialist_score = summarize(specialist)
        robust_score = summarize(robust)
        self.assertGreater(specialist_score["mean_match_points"], robust_score["mean_match_points"])
        self.assertLess(specialist_score["robust_score"], robust_score["robust_score"])
        self.assertEqual(robust_score["worst_arena_points"], 0.5)

    def test_rejects_missing_duplicate_or_invalid_matches(self):
        allied = match("ridge", "Allied", 1)
        for rows in ([allied], [allied, allied], [allied, match("ridge", "Enemy", 0, float("nan"))]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                summarize(rows)

    def test_lower_tail_breaks_equal_worst_and_mean_points(self):
        sides = ("Allied", "Enemy")
        ratings = [[-1, -1, 0, 0, 1, 1], [-1, 0, 0, 0, 0, 1]]
        summaries = [summarize([match(str(i), side, win) for i, win in enumerate(values) for side in sides])
                     for values in ratings]
        self.assertEqual(summaries[0]["robust_score"], summaries[1]["robust_score"])
        self.assertGreater(summaries[1]["lower_tail_score"], summaries[0]["lower_tail_score"])

    def test_verification_applies_holm_and_rejects_one_regression(self):
        rows = [
            {**match(f"generated_{family}_42_{variant:02}", side, 1), "split": "HOLDOUT"}
            for family in PROCEDURAL_FAMILIES
            for variant in range(8)
            for side in ("Allied", "Enemy")
        ]
        passed = verify_families(rows, 42, 8)
        self.assertTrue(passed["gate_passed"])
        self.assertAlmostEqual(passed["families"]["ridge"]["p_holm"], 5 / 256)
        rows[0]["win"], rows[1]["win"] = -1, 0
        failed = verify_families(rows, 42, 8)
        self.assertFalse(failed["gate_passed"])
        self.assertEqual(failed["families"]["ridge"]["worst_points"], 0.25)
        with self.assertRaises(ValueError):
            verify_families(rows[:-2], 42, 8)

    def test_family_floor_keeps_deployments_distinct(self):
        sides = ("Allied", "Enemy")
        arenas = ["generated_ridge_42_00", "generated_ridge_42_01",
                  "approach_ridge_42_00", "approach_ridge_42_01"]
        common = [match(arena, side, 0) for arena in arenas for side in sides]
        specialist = [match(arena, side, 1 if arena.startswith("approach") else -1)
                      for arena in arenas for side in sides]
        balanced, uneven = map(summarize, (common, specialist))
        self.assertEqual(balanced["mean_match_points"], uneven["mean_match_points"])
        self.assertEqual(balanced["worst_family_points"], 0.5)
        self.assertEqual(uneven["worst_family_points"], 0.0)
        self.assertGreater(balanced["family_floor_score"], uneven["family_floor_score"])


if __name__ == "__main__":
    unittest.main()
