import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import ml_lab_engine as engine
import ml_lab_host_score as host
import ml_lab_looplab as bridge


ROOT = Path(__file__).resolve().parent.parent


def _has_looplab() -> bool:
    try:
        return importlib.util.find_spec("looplab") is not None
    except (ImportError, OSError, ValueError):
        return False


class LoopLabTaskTests(unittest.TestCase):
    def setUp(self):
        self.catalog = engine.load_catalog()

    def resolved(self, trainer="battle", **parameters):
        return engine.normalize_experiment(
            {"trainer": trainer, "parameters": parameters}, self.catalog
        )

    def test_task_reuses_the_shared_schema_and_fixed_worker(self):
        resolved = self.resolved(policy_version=18, target_pairs=[], dataset_samples=128)
        task = bridge.build_task(resolved, self.catalog)
        self.assertEqual(task["direction"], "max")
        self.assertEqual(task["repo"], str(ROOT))
        self.assertEqual(task["seed_mode"], "tracked")
        self.assertIn("looplab-experiment.json", task["edit_surface"])
        self.assertIn("scripts/ml_lab_looplab.py", task["protect"])
        self.assertIn("data/walking-ml.ron", task["protect"])
        self.assertIn("data/battle-ai-ml.ron", task["protect"])
        self.assertNotIn("scripts/ml_lab_looplab.py", task["edit_surface"])
        self.assertEqual(task["cmd"]["host_scorer"]["env"]["RTS_ML_BATTLE_POLICY_VERSION"], "18")
        self.assertEqual(task["cmd"]["metric"]["subject_glob"], ["ml-run/model.ron"])
        self.assertEqual(task["cmd"]["stages"][0]["role"], "training")
        self.assertEqual(task["cmd"]["stages"][0]["gpus"], 0)
        cuda_task = bridge.build_task(self.resolved(qat_device="cuda"), self.catalog)
        self.assertEqual(cuda_task["cmd"]["stages"][0]["gpus"], 1)
        reference = task["references"][0]
        self.assertEqual(reference["path"], str(ROOT / "target" / "sim-test" / "train_battle_ai_ml.exe"))
        self.assertEqual(reference["name"], "train_battle_ai_ml.exe")
        scorer = Path(task["cmd"]["host_scorer"]["command"][1])
        self.assertFalse(scorer.is_relative_to(ROOT))
        self.assertEqual(scorer.name, "ml_lab_host_score.py")

    def test_navigation_scoring_uses_the_same_base_model(self):
        task = bridge.build_task(self.resolved("navigation"), self.catalog)
        command = task["cmd"]["host_scorer"]["command"]
        self.assertEqual(
            Path(command[command.index("--base-ron") + 1]),
            ROOT / "data" / "walking-ml.ron",
        )

    def test_validation_seed_is_explicit_and_limited_to_battle(self):
        task = bridge.build_task(self.resolved(), self.catalog, validation_seed=42)
        command = task["cmd"]["host_scorer"]["command"]
        self.assertEqual(command[command.index("--arena-seed") + 1], "42")
        with self.assertRaises(engine.ExperimentError):
            bridge.build_task(self.resolved("walking"), self.catalog, validation_seed=42)
        with self.assertRaises(engine.ExperimentError):
            bridge.build_task(self.resolved(), self.catalog, validation_seed=-1)

    def test_host_materialization_refuses_the_editable_repo(self):
        with self.assertRaises(engine.ExperimentError):
            bridge.materialize_host(ROOT, ROOT / "out" / "host")

    def test_host_materialization_writes_only_the_two_scoring_modules(self):
        with tempfile.TemporaryDirectory() as temporary:
            target = Path(temporary) / "host"
            bridge.materialize_host(ROOT, target)
            self.assertEqual(
                sorted(path.name for path in target.iterdir()),
                ["ml_lab_host_score.py", "score_battle_ai_ml.py"],
            )
            self.assertEqual(
                (target / "ml_lab_host_score.py").read_bytes(),
                (ROOT / "scripts" / "ml_lab_host_score.py").read_bytes(),
            )

    @unittest.skipUnless(_has_looplab(), "LoopLab test environment is optional")
    def test_looplab_accepts_the_generated_repo_task(self):
        from looplab.adapters.tasks import validate_task

        with tempfile.TemporaryDirectory() as temporary:
            host_dir = bridge.materialize_host(ROOT, Path(temporary) / "host")
            task = bridge.build_task(self.resolved(), self.catalog, host_dir=host_dir)
            parsed = validate_task(task)
            self.assertTrue(parsed.eval.host_scorer)


class LoopLabFitTests(unittest.TestCase):
    def test_fit_runs_once_inside_the_candidate_workdir(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = root / "experiment.json"
            config.write_text(json.dumps({"trainer": "battle", "parameters": {"generations": 0}}))
            args = argparse.Namespace(experiment=config, worker=Path("worker.exe"))

            def fake_run(command, cwd, check):
                self.assertFalse(check)
                self.assertEqual(Path(cwd), root)
                run = root / "ml-run"
                run.mkdir()
                (run / "model.ron").write_text("model")
                return subprocess.CompletedProcess(command, 0)

            with mock.patch("pathlib.Path.cwd", return_value=root), mock.patch(
                "ml_lab_looplab.subprocess.run", side_effect=fake_run
            ):
                result = bridge.fit(args)
            self.assertEqual(result["status"], "complete")
            self.assertEqual(result["model"], "ml-run/model.ron")
            with mock.patch("pathlib.Path.cwd", return_value=root), self.assertRaises(engine.ExperimentError):
                bridge.fit(args)

    def test_fit_uses_local_worker_only_outside_looplab(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = root / "experiment.json"
            config.write_text(json.dumps({"trainer": "battle", "parameters": {"generations": 0}}))
            args = argparse.Namespace(experiment=config, worker=None)
            worker = bridge.worker_path(
                root / "target" / "sim-test", engine.load_catalog()["battle"]
            )
            worker.parent.mkdir(parents=True)
            worker.write_text("local worker")

            def fake_run(command, cwd, check):
                self.assertEqual(Path(command[command.index("--worker") + 1]), worker)
                (root / "ml-run").mkdir()
                (root / "ml-run" / "model.ron").write_text("model")
                return subprocess.CompletedProcess(command, 0)

            with mock.patch("pathlib.Path.cwd", return_value=root), mock.patch.dict(
                os.environ, {"LOOPLAB_EVAL_WORKDIR": ""}
            ), mock.patch("ml_lab_looplab.subprocess.run", side_effect=fake_run):
                self.assertEqual(bridge.fit(args)["status"], "complete")

    def test_fit_refuses_missing_fixed_worker_inside_looplab(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = root / "experiment.json"
            config.write_text(json.dumps({"trainer": "battle", "parameters": {"generations": 0}}))
            args = argparse.Namespace(experiment=config, worker=None)
            with mock.patch("pathlib.Path.cwd", return_value=root), mock.patch.dict(
                os.environ, {"LOOPLAB_EVAL_WORKDIR": str(root)}
            ), self.assertRaisesRegex(engine.ExperimentError, "фиксированный worker"):
                bridge.fit(args)


class HostScoreTests(unittest.TestCase):
    def args(self, root, trainer="walking"):
        model = root / "ml-run" / "model.ron"
        model.parent.mkdir()
        model.write_text("model")
        worker = root / "worker.exe"
        worker.write_text("worker")
        return argparse.Namespace(
            model=model,
            worker=worker,
            trainer=trainer,
            report=root / "score.csv",
            base_ron=root / "base.ron",
            arena_seed=None,
            variants=1,
            threads=2,
        )

    def test_walking_score_uses_only_finite_holdout_rows(self):
        with tempfile.TemporaryDirectory() as temporary:
            args = self.args(Path(temporary))

            def fake_run(command, cwd, env, text, encoding, capture_output, check):
                self.assertEqual(
                    command,
                    [
                        str(args.worker.resolve()),
                        "--benchmark",
                        str(args.model.resolve()),
                        "--csv",
                        str(args.report.resolve()),
                        "--threads",
                        "2",
                    ],
                )
                self.assertEqual(env["RTS_ML_THREADS"], "2")
                args.report.write_text(
                    "split,scenario,base_score,ml_score\n"
                    "TRAIN,a,0,1000\nHOLDOUT_UNSEEN,b,0,2\nHOLDOUT_UNSEEN,c,0,4\n"
                )
                return subprocess.CompletedProcess(command, 0, stdout="", stderr="")

            with mock.patch("ml_lab_host_score.subprocess.run", side_effect=fake_run):
                result = host.score(args)
            self.assertEqual(result["metric"], 3)
            self.assertEqual(result["metric_name"], "walking_holdout_score")
            self.assertTrue(result["measured"])
            self.assertEqual(result["worker_sha256"], host.digest(args.worker))

    def test_navigation_gate_is_reported_separately_from_its_score(self):
        with tempfile.TemporaryDirectory() as temporary:
            args = self.args(Path(temporary), "navigation")

            def fake_run(command, cwd, env, text, encoding, capture_output, check):
                self.assertEqual(
                    command,
                    [
                        str(args.worker.resolve()),
                        "--benchmark",
                        str(args.base_ron.resolve()),
                        str(args.model.resolve()),
                        str(args.report.resolve()),
                    ],
                )
                self.assertEqual(env["RTS_ML_THREADS"], "2")
                args.report.write_text("split,arena,v4_score,v5_score\nHOLDOUT,b,1,7\n")
                return subprocess.CompletedProcess(command, 0, stdout="PROMOTION_GATE: FAIL", stderr="")

            with mock.patch("ml_lab_host_score.subprocess.run", side_effect=fake_run):
                result = host.score(args)
            self.assertEqual(result["metric"], 7)
            self.assertEqual(result["gate_passed"], 0)

    def test_battle_holdout_score_loads_sibling_scorer_hermetically(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            host_dir = bridge.materialize_host(ROOT, root / "host")
            spec = importlib.util.spec_from_file_location(
                "_isolated_host_scorer", host_dir / "ml_lab_host_score.py"
            )
            isolated = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(isolated)
            args = self.args(root, "battle")

            def fake_run(command, cwd, env, text, encoding, capture_output, check):
                self.assertEqual(
                    command,
                    [
                        str(args.worker.resolve()),
                        "--benchmark",
                        str(args.model.resolve()),
                        str(args.report.resolve()),
                    ],
                )
                args.report.write_text(
                    "split,arena,side,win,score\n"
                    "TRAIN,skirmish_ridge_cover_3v3,Allied,-1,-500\n"
                    "TRAIN,skirmish_ridge_cover_3v3,Enemy,-1,-500\n"
                    "HOLDOUT,holdout_canyon_ambush_4v4,Allied,1,120\n"
                    "HOLDOUT,holdout_canyon_ambush_4v4,Enemy,1,140\n",
                    encoding="utf-8",
                )
                return subprocess.CompletedProcess(command, 0, stdout="", stderr="")

            with mock.patch.object(isolated.subprocess, "run", side_effect=fake_run):
                result = isolated.score(args)
            self.assertEqual(result["metric_name"], "battle_holdout_robust")
            self.assertEqual(result["wins"], 2)
            self.assertEqual(result["losses"], 0)

    def test_start_writes_launch_report_on_preflight_or_missing_worker_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            report = root / "launch.json"
            host_dir = root / "host"
            empty_workers = root / "empty-workers"
            empty_workers.mkdir()
            with mock.patch(
                "sys.argv",
                [
                    "ml_lab_looplab.py",
                    "start",
                    "battle",
                    "--worker-root",
                    str(empty_workers),
                    "--host-dir",
                    str(host_dir),
                    "--launch-report",
                    str(report),
                ],
            ):
                code = bridge.main()
            self.assertEqual(code, 1)
            payload = json.loads(report.read_text(encoding="utf-8"))
            self.assertEqual(payload["status"], "failed")
            self.assertIn("train_battle_ai_ml", payload["error"])


if __name__ == "__main__":
    unittest.main()
