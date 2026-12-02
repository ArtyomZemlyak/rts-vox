import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

import train_plan_search as ps


def _features(seed: int) -> list[int]:
    return [((seed + i * 7) % 80) - 40 for i in range(ps.FEATURES)]


class PlanSearchTests(unittest.TestCase):
    def _write_tsv(self, root: Path) -> Path:
        path = root / "trials.tsv"
        zero = [0] * ps.FEATURES
        strong = [0] * ps.FEATURES
        strong[0] = 100
        strong[5] = 90
        strong[18] = 80
        weak = [0] * ps.FEATURES
        weak[0] = -80
        rows = [
            ("arena_a", "Allied", "base", json.dumps(zero), "0.0", "-1", "-200.0"),
            ("arena_a", "Allied", "focus", json.dumps(strong), "18.5", "1", "250.0"),
            ("arena_a", "Allied", "cover", json.dumps(weak), "-6.0", "-1", "-300.0"),
            ("arena_b", "Enemy", "base", json.dumps(zero), "0.0", "0", "0.0"),
            ("arena_b", "Enemy", "focus", json.dumps(strong), "15.0", "1", "180.0"),
        ]
        lines = ["arena\tside\tplan\tfeatures\tshort_delta\twin\tscore"]
        lines.extend("\t".join(row) for row in rows)
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        return path

    def test_load_trials_select_and_evaluate_validate_invariants(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            path = self._write_tsv(root)
            states = ps.load_trials([path])
            self.assertEqual(len(states), 2)

            base_eval = ps.evaluate(states, "base")
            self.assertEqual(base_eval["gain"], 0.0)
            self.assertEqual(base_eval["choices"]["base"], 2)

            short_eval = ps.evaluate(states, "short")
            self.assertEqual(short_eval["choices"]["focus"], 2)
            self.assertGreater(short_eval["gain"], 0.0)

            oracle_eval = ps.evaluate(states, "oracle")
            self.assertGreaterEqual(oracle_eval["points"], short_eval["points"])

            weights = [0] * ps.FEATURES
            weights[0] = 2000
            learned_eval = ps.evaluate(states, "learned", weights)
            self.assertEqual(learned_eval["selected"]["arena_a/Allied"], "focus")

            bad = root / "missing_base.tsv"
            bad.write_text(
                "arena\tside\tplan\tfeatures\tshort_delta\twin\tscore\n"
                f"arena_c\tAllied\tfocus\t{json.dumps(_features(1))}\t5.0\t1\t10.0\n",
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                ps.load_trials([bad])

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "numpy is optional")
    def test_fit_respects_opening_only_feature_mask(self):
        with tempfile.TemporaryDirectory() as temporary:
            states = ps.load_trials([self._write_tsv(Path(temporary))])
            full = ps.fit(states, opening_only=False)
            opening = ps.fit(states, opening_only=True)
            self.assertEqual(len(full), ps.FEATURES)
            self.assertEqual(len(opening), ps.FEATURES)
            self.assertNotEqual(full[5], 0)
            for idx in range(ps.FEATURES):
                if idx not in ps.OPENING_FEATURES:
                    self.assertEqual(opening[idx], 0)

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "numpy is optional")
    def test_opening_interactions_match_signed_runtime_quantization(self):
        import numpy as np
        import train_opening_scout as scout

        context = np.zeros(scout.CONTEXT)
        context[[10, 2, 3, scout.COMMON, scout.COMMON + 5]] = [100, 31, 96, 63, 105]
        weights = np.zeros(scout.INTERACTIONS, dtype=np.int32)
        weights[[0, 2, 6, 8]] = [7, 11, 13, 17]
        values = np.rint(scout.interactions_of(context / 127) * 127).astype(np.int32)
        self.assertEqual(int(values @ weights), -72)

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "numpy is optional")
    def test_opening_duration_groups_preserve_other_tactics_in_shortlist(self):
        import numpy as np
        import train_opening_scout as scout

        def row(score, win):
            return np.zeros(scout.CONTEXT), np.zeros(ps.FEATURES), score, score, win

        key = ("crossing", "Allied")
        states = {key: {"base": row(0, -1), "focus": row(200, -1),
                        "brief-focus": row(150, -1), "spread": row(300, 1)}}
        model = np.zeros(len(scout.NAMES) + scout.INPUTS, dtype=np.int64)
        for plan, score in (("focus", 4), ("brief-focus", 3), ("spread", 2)):
            model[scout.NAMES.index(plan)] = score
        ordinary = scout.compare(states, {key: model}, 2, initial_only=True)
        grouped = scout.compare(states, {key: model}, 2, initial_only=True, group_durations=True)
        self.assertEqual(ordinary["selected"]["crossing/Allied"]["scout"], "focus")
        self.assertEqual(grouped["selected"]["crossing/Allied"]["scout"], "spread")
        self.assertEqual(grouped["scout_forecasts"], ordinary["scout_forecasts"])

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "numpy is optional")
    def test_opening_scout_reuses_normal_equations_across_overlapping_folds(self):
        import numpy as np
        import train_opening_scout as scout

        keys = [(f"arena_{n}", "Allied") for n in range(5)]
        states, rows, labels = {}, {}, {}
        for n, key in enumerate(keys):
            base = np.zeros(scout.CONTEXT), np.zeros(ps.FEATURES), 0.0, 0.0, -1
            features = np.array([((n + i * 7) % 80) / 127 for i in range(scout.CONTEXT)])
            plan = features, np.zeros(ps.FEATURES), 100.0 - n * 25, 50.0 + n * 30, 1
            states[key] = {"base": base, "focus": plan}
            rows[key] = scout.inputs("focus", plan, base, initial_only=True)
            labels[key] = (np.tanh(plan[2] / 400) + np.tanh(plan[3] / 400)) / 2
        excluded = (set(), set(keys[:2]), set(keys[1:4]))
        fitted = scout.fit_models(states, excluded, "cpu", initial_only=True)
        penalty = 1.5 * np.eye(len(rows[keys[0]]))
        for omit, coefficients in zip(excluded, fitted, strict=True):
            values = np.stack([rows[key] for key in keys if key not in omit])
            targets = np.array([labels[key] for key in keys if key not in omit])
            direct = np.linalg.solve(values.T @ values + penalty, values.T @ targets)
            np.testing.assert_array_equal(coefficients, np.rint(direct * scout.SCALE))

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "numpy is optional")
    def test_terminal_scout_learns_known_changes_in_match_points(self):
        import numpy as np
        import train_opening_scout as scout

        def row(win, short):
            return np.zeros(scout.CONTEXT), np.zeros(ps.FEATURES), short, short, win

        state = ("terrain", "Enemy")
        known = {"base": row(-1, 0), "left": row(1, -300), "right": row(0, 300)}
        weights = scout.fit_models({state: known}, [set()], "cpu", initial_only=True,
                                   terminal_only=True)[0]
        partial = {**known, "focus": row(None, 800)}
        partial_weights = scout.fit_models({state: partial}, [set()], "cpu", initial_only=True,
                                           terminal_only=True)[0]
        self.assertGreater(weights[scout.NAMES.index("left")], weights[scout.NAMES.index("right")])
        np.testing.assert_array_equal(weights, partial_weights)

    @unittest.skipUnless(
        importlib.util.find_spec("numpy") and importlib.util.find_spec("torch"),
        "numpy and PyTorch are optional",
    )
    def test_listwise_ranker_holds_out_states_and_compares_known_outcomes(self):
        import numpy as np
        import torch
        import train_opening_scout as scout

        def row(win):
            return np.zeros(scout.CONTEXT), np.zeros(ps.FEATURES), 0.0, 0.0, win

        left, right, incomplete = [(name, "Allied") for name in ("left", "right", "incomplete")]
        states = {
            left: {"base": row(0), "left": row(1), "right": row(-1)},
            right: {"base": row(0), "left": row(-1), "right": row(1)},
            incomplete: {"base": row(0), "left": row(1), "right": row(None)},
        }
        threads = torch.get_num_threads()
        try:
            torch.set_num_threads(1)
            weights = scout.fit_listwise(states, [{left}] * 33 + [{right}], "cpu", 0.5,
                                         initial_only=True)
            partial = {left: {"base": row(None), "left": row(1), "right": row(-1), "focus": row(None)}}
            partial_weights = scout.fit_listwise(partial, [set()], "cpu", 0.5, initial_only=True)[0]
            pair = {left: {"base": row(-1), "left": row(1), "right": row(None)}}
            pair_weights = scout.fit_listwise(pair, [set()], "cpu", 0.5, initial_only=True)[0]
        finally:
            torch.set_num_threads(threads)
        a, b = scout.NAMES.index("left"), scout.NAMES.index("right")
        self.assertGreater(weights[0, b], weights[0, a])
        self.assertGreater(weights[-1, a], weights[-1, b])
        self.assertGreater(partial_weights[a], partial_weights[b])
        self.assertGreater(pair_weights[a], pair_weights[b])
        np.testing.assert_array_equal(weights[0], weights[32])

    def test_partial_terminal_results_are_optional_and_both_columns_agree(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "results.tsv"
            features = json.dumps([0] * ps.FEATURES)
            rows = ("arena\tside\tplan\tfeatures\tshort_delta\twin\tscore\n"
                    f"arena\tAllied\tbase\t{features}\t0\t\t\n"
                    f"arena\tAllied\tleft\t{features}\t20\t1\t30\n")
            path.write_text(rows, encoding="utf-8")
            trial = ps.load_trials([path], outcomes_required=False)
            self.assertEqual(trial["arena", "Allied"]["base"][2:], (None, None))
            self.assertEqual(trial["arena", "Allied"]["left"][2:], (1, 30.0))
            with self.assertRaisesRegex(ValueError, "Incomplete outcome"):
                ps.load_trials([path])
            path.write_text(rows.replace("\t1\t30", "\t1\t"), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "Incomplete outcome"):
                ps.load_trials([path], outcomes_required=False)

    def test_finish_gain_priority_values_a_draw_after_a_loss(self):
        from train_contact_priority import fit_finish

        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "finish.tsv"
            fields = "arena\tside\tearly_plan\tearly_tick\tfinish_tick\tplan\twin\tshared\n"
            prefix = "arena\tAllied\tbase\t0\t100\t"
            rows = ("base\t-1\t0", "pressure\t0\t0", "focus\t-1\t0", "cover\t0\t1")
            path.write_text(fields + "".join(prefix + row + "\n" for row in rows), encoding="utf-8")
            wins, _ = fit_finish([path])
            gains, report = fit_finish([path], reward_gains=True)
            self.assertEqual(wins["pressure"], 0)
            self.assertGreater(gains["pressure"], 0)
            self.assertEqual(gains["focus"], 0)
            self.assertEqual(gains["cover"], 0)
            self.assertEqual(report["states_with_outcome_improvement"], 1)


if __name__ == "__main__":
    unittest.main()
