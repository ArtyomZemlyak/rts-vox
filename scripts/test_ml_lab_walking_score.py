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
from walking_start_route import DEBRIS_KIND, FEATURES as START_FEATURES, KIND as START_ROUTE_KIND, StartRoute, features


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
            python = root / "python.exe"
            python.write_bytes(b"python")
            worker = root / "worker"
            worker.write_bytes(b"native-worker")
            args = SimpleNamespace(python=python, worker=worker, host_dir=root / "host",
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
            python = root / "python.exe"
            python.write_bytes(b"python")
            worker = root / "worker"
            worker.write_bytes(b"native-worker")
            args = SimpleNamespace(python=python, worker=worker, host_dir=root / "host",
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

    def test_debris_task_keeps_all_families_and_tests_both_missing_attachments(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            python = root / "python.exe"
            python.write_bytes(b"python")
            worker = root / "worker"
            worker.write_bytes(b"native-worker")
            args = SimpleNamespace(python=python, worker=worker, host_dir=root / "host",
                                   episodes=24, workers=1, train_seed=123000,
                                   validation_seed=124000, validation_pairs=2,
                                   holdout_seed=125000, holdout_pairs=8, method=DEBRIS_KIND)
            task = build_task(args)
            self.assertEqual(task["id"], "rts_vox_start_route_debris")
            self.assertIn(DEBRIS_KIND, task["cmd"]["stages"][0]["command"])
            plan = trials(args.validation_seed, 2, DEBRIS_KIND)
            self.assertEqual({row[0][0] for row in plan}, set(SURFACES))
            self.assertEqual({row[0][2] for row in plan if row[0][0] == "boulders"}, {6, 7})
            subject = root / SUBJECT
            subject.parent.mkdir()
            contents = dict(version=3, kind=DEBRIS_KIND, weights=[0] * START_FEATURES, back_short_sides=[-1])
            subject.write_text(json.dumps(contents), encoding="utf-8")
            self.assertEqual(load_policy(root, subject, DEBRIS_KIND)[1], contents)
            contents["back_short_sides"] = [0]
            subject.write_text(json.dumps(contents), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "coefficients"):
                load_policy(root, subject, DEBRIS_KIND)

    def test_short_retreat_is_learned_from_one_side_of_a_matched_course(self):
        calls = []
        side = -1
        branches = [dict(action=action, arrived=action == 2, remaining=8 if action == 2 else 98,
                         elapsed=420, hash=10 + action, done=True) for action in (0, 1, 2)]

        def respond(request):
            calls.append(request)
            if request == "START_DEBRIS_CONTEXT":
                return dict(forward=416, lateral=58, back_short_side=side)
            if request == "COMPARE_DEBRIS_ROUTES":
                return dict(branches=branches)
            if request == "START_BACK_SHORT":
                return dict(back_short=True)
            self.fail(f"Unexpected request {request}")

        learner = StartRoute(method=DEBRIS_KIND)
        worker = SimpleNamespace(call=respond)
        case = ("boulders", "spider", 6, 58)
        learner.begin(worker, case, True)
        self.assertEqual(learner.opening, 0)
        self.assertEqual(learner.back_short_sides, set())
        learner.update(None, 0, dict(terminated=False, truncated=True, arrived=False, ticks=420,
                                     observation=[0, 0, 98], end_hash=10))
        self.assertEqual(learner.policy(3)["back_short_sides"], [-1])
        self.assertEqual(learner.comparisons, 3)
        saved = StartRoute(learner.policy(3), DEBRIS_KIND)
        saved.begin(worker, case, False)
        self.assertEqual(saved.opening, 2)
        side = 0
        saved.begin(worker, case, False, prepared_leg_loss=True)
        self.assertEqual(saved.opening, 0)
        self.assertEqual(calls.count("START_BACK_SHORT"), 1)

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
