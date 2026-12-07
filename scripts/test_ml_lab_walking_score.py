import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest

from ml_lab_looplab_walking import build_task
from ml_lab_walking_score import ACTIONS, FEATURES, SUBJECT, SURFACES, load_policy, summarize, trials


class WalkingLoopLabTests(unittest.TestCase):
    def test_seed_boundaries_are_checked_after_expanding_the_training_preview(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            worker = root / "worker"
            worker.write_bytes(b"native-worker")
            args = SimpleNamespace(python=Path(sys.executable), worker=worker, host_dir=root / "host",
                                   episodes=8, workers=1, train_seed=48572938127,
                                   validation_seed=48572938190, validation_pairs=1,
                                   holdout_seed=59347220984, holdout_pairs=4)
            with self.assertRaisesRegex(ValueError, "disjoint"):
                build_task(args)
            args.validation_seed = 52333888131
            task = build_task(args)
            self.assertEqual(task["cmd"]["metric"]["subject_glob"], [SUBJECT])
            self.assertNotIn(str(args.validation_seed), json.dumps(task))
            self.assertNotIn(str(args.holdout_seed), json.dumps(task))
            self.assertEqual(len(trials(args.holdout_seed, 4)), 64)

    def test_walking_score_prioritizes_the_weakest_family(self):
        balanced = [dict(family=family, candidate=True, rules=True) for family in SURFACES]
        risky = [dict(family=family, candidate=index != 0, rules=index == 0)
                 for index, family in enumerate(SURFACES)]
        lower = summarize(risky)
        self.assertGreater(lower["overall_delta"], 0)
        self.assertLess(lower["metric"], summarize(balanced)["metric"])
        self.assertEqual(lower["by_family"][SURFACES[0]]["regressions"], 1)

    def test_scorer_requires_bounded_coefficients_from_the_node_subject(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory).resolve()
            subject = workspace / SUBJECT
            subject.parent.mkdir()
            policy = dict(version=3, kind="paired-recovery", weights=[[0] * ACTIONS for _ in range(FEATURES)])
            subject.write_text(json.dumps(policy), encoding="utf-8")
            self.assertEqual(load_policy(workspace, subject)[1], policy)
            policy["weights"][0][0] = 1000001
            subject.write_text(json.dumps(policy), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "coefficients"):
                load_policy(workspace, subject)


if __name__ == "__main__":
    unittest.main()
