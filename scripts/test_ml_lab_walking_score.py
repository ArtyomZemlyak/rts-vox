import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from ml_lab_looplab_walking import build_task
from ml_lab_walking_score import ACTIONS, FEATURES, SUBJECT, SURFACES, load_policy, summarize, trials
from train_walking_rl import VerificationBroadcast, episode
from walking_start_route import FEATURES as START_FEATURES, KIND as START_ROUTE_KIND, features


class WalkingLoopLabTests(unittest.TestCase):
    def test_verification_streams_a_pair_without_saving_every_tape(self):
        requests = []
        initial = dict(ticks=0, observation=[0, 0, 52], goal=[128, 64], terminated=False, truncated=False)

        def respond(request):
            requests.append(request)
            operation = request.split()[0]
            if operation == "RESET":
                return initial
            if operation == "SNAPSHOT":
                return dict(tick=8, commands=[])
            if operation == "STEP":
                return dict(initial, tick=20, ticks=12, arrived=True, terminated=True, reward=1.0,
                            commands=[7], end_hash=42)
            self.fail(f"Unexpected request {operation}")

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            stream = VerificationBroadcast(root / "attempt-00000007.rtsr", 1, "Обычные правила")
            with patch("ml_lab_events.run_directory", return_value=root), patch("ml_lab_events.emit") as emit:
                result = episode(SimpleNamespace(call=respond), ("forest", "spider", 5, 58),
                                 root / "heartbeat", live_step=7, decisions=[], verification_broadcast=stream)
                self.assertTrue(result["arrived"])
                self.assertEqual(len(emit.call_args_list), 2)
                for event in emit.call_args_list:
                    self.assertEqual(event.args, ("live_attempt",))
                    self.assertEqual((event.kwargs["ordinal"], event.kwargs["stage"], event.kwargs["step"]),
                                     (7, "rl_verify", 1))
                    self.assertIn("Обычные правила", event.kwargs["label"])
                self.assertEqual(emit.call_args_list[-1].kwargs["end_hash"], 42)
            self.assertEqual(requests[0], "RESET forest spider 5 58 1")
            self.assertEqual(len(requests), 3)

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

    def test_start_route_export_has_its_own_policy_and_prepared_trials(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            worker = root / "worker"
            worker.write_bytes(b"native-worker")
            args = SimpleNamespace(python=Path(sys.executable), worker=worker, host_dir=root / "host",
                                   episodes=8, workers=1, train_seed=123000,
                                   validation_seed=124000, validation_pairs=1,
                                   holdout_seed=125000, holdout_pairs=8, method=START_ROUTE_KIND)
            task = build_task(args)
            self.assertEqual(task["editables"][0]["surface"], ["scripts/walking_start_route.py"])
            self.assertNotIn(str(args.holdout_seed), json.dumps(task))
            self.assertEqual(len(trials(args.holdout_seed, 8, START_ROUTE_KIND)), 128)
            self.assertEqual(sum(row[3] for row in trials(args.holdout_seed, 8, START_ROUTE_KIND)), 16)
            self.assertEqual(len(features("split-stair", 5, False, 416, 58)), START_FEATURES)
            subject = root / SUBJECT
            subject.parent.mkdir()
            subject.write_text(json.dumps(dict(version=3, kind=START_ROUTE_KIND, weights=[0] * START_FEATURES)),
                               encoding="utf-8")
            load_policy(root, subject, START_ROUTE_KIND)
            with self.assertRaisesRegex(ValueError, "paired-recovery"):
                load_policy(root, subject)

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
