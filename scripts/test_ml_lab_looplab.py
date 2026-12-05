import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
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
        editable, = task["editables"]
        self.assertEqual(editable["name"], bridge.EDITABLE_NAME)
        self.assertEqual(editable["path"], str(ROOT))
        self.assertEqual(editable["seed_mode"], "tracked")
        self.assertEqual(editable["seed_exclude"], ["target/**", "**/*.exe", "**/*.pdb", "out/**"])
        self.assertIn("looplab-experiment.json", editable["surface"])
        self.assertIn("scripts/ml_lab_looplab.py", editable["protect"])
        self.assertIn("data/walking-ml.ron", editable["protect"])
        self.assertIn("data/battle-ai-ml.ron", editable["protect"])
        self.assertNotIn("scripts/ml_lab_looplab.py", editable["surface"])
        self.assertEqual(task["cmd"]["host_scorer"]["env"]["RTS_ML_BATTLE_POLICY_VERSION"], "18")
        self.assertEqual(task["cmd"]["metric"]["subject_glob"], ["ml-run/model.ron"])
        self.assertEqual(task["cmd"]["stages"][0]["role"], "training")
        self.assertNotIn("gpus", task["cmd"]["stages"][0])
        self.assertEqual(task["cmd"]["stages"][0]["command"][1], "rts-vox/scripts/ml_lab_looplab.py")
        reference = task["references"][0]
        self.assertTrue(reference["mount"])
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

    def test_external_task_pins_worker_and_navigation_base_outside_source_tree(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            repo = root / "repo"
            workers = repo / "workers"
            workers.mkdir(parents=True)
            worker = bridge.worker_path(workers, self.catalog["navigation"])
            worker.write_bytes(b"first worker")
            base = repo / "data" / "walking-ml.ron"
            base.parent.mkdir()
            base.write_bytes(b"first base")
            options = dict(repo=repo, worker_root=workers, host_dir=root / "host", freeze_inputs=True)
            task = bridge.build_task(self.resolved("navigation"), self.catalog, **options)
            command = task["cmd"]["host_scorer"]["command"]
            mounted = Path(task["references"][0]["path"])
            self.assertEqual(Path(command[command.index("--worker") + 1]), mounted)
            base_snapshot = Path(command[command.index("--base-ron") + 1])
            worker.write_bytes(b"second worker")
            base.write_bytes(b"second base")
            self.assertFalse(mounted.is_relative_to(repo))
            self.assertFalse(base_snapshot.is_relative_to(repo))
            self.assertEqual(mounted.read_bytes(), b"first worker")
            self.assertEqual(base_snapshot.read_bytes(), b"first base")
            updated = bridge.build_task(self.resolved("navigation"), self.catalog, **options)
            self.assertNotEqual(updated["references"][0]["path"], str(mounted))

    def test_score_only_task_has_a_writable_model_subject_and_no_fit_stage(self):
        task = bridge.build_task(self.resolved(), self.catalog, score_only=True)
        self.assertEqual(task["editables"][0]["surface"], [bridge.SCORE_MODEL])
        self.assertEqual(task["cmd"]["metric"]["subject_glob"], [bridge.SCORE_SUBJECT])
        self.assertEqual(task["cmd"]["stages"], [])
        self.assertNotIn("command", task["cmd"])
        self.assertFalse(task["references"][0]["mount"])

    def test_validation_seed_is_explicit_and_limited_to_battle(self):
        task = bridge.build_task(self.resolved(), self.catalog, validation_seed=42)
        command = task["cmd"]["host_scorer"]["command"]
        self.assertEqual(command[command.index("--arena-seed") + 1], "42")
        with self.assertRaises(engine.ExperimentError):
            bridge.build_task(self.resolved("walking"), self.catalog, validation_seed=42)
        with self.assertRaises(engine.ExperimentError):
            bridge.build_task(self.resolved(), self.catalog, validation_seed=-1)

    def test_tanks10_has_its_own_validation_arenas(self):
        resolved = self.resolved(arena_seed=42, arena_family="tanks10")
        task = bridge.build_task(resolved, self.catalog)
        command = task["cmd"]["host_scorer"]["command"]
        self.assertEqual(command[command.index("--arena-family") + 1], "tanks10")
        self.assertEqual(command[command.index("--variants") + 1], "2")
        self.assertEqual(command[command.index("--arena-seed") + 1], str(42 ^ (1 << 30)))
        with self.assertRaises(engine.ExperimentError):
            bridge.build_task(resolved, self.catalog, validation_seed=42)

    def test_host_materialization_refuses_the_editable_repo(self):
        with self.assertRaises(engine.ExperimentError):
            bridge.materialize_host(ROOT, ROOT / "out" / "host")

    def test_host_materialization_writes_only_the_two_scoring_modules(self):
        with tempfile.TemporaryDirectory() as temporary:
            host = Path(temporary) / "host"
            target = bridge.materialize_host(ROOT, host)
            self.assertEqual(bridge.materialize_host(ROOT, host), target)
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
            for score_only in (False, True):
                task = bridge.build_task(self.resolved(), self.catalog, host_dir=host_dir, score_only=score_only)
                parsed = validate_task(task)
                self.assertTrue(parsed.eval.host_scorer)


class LoopLabSidecarTests(unittest.TestCase):
    def test_legacy_task_retry_only_after_preflight_schema_refusal(self):
        resolved = engine.normalize_experiment({"trainer": "battle"}, engine.load_catalog())
        task = bridge.build_task(resolved, engine.load_catalog())
        refused = {
            "ok": False, "steps": [{"step": "preflight", "ok": False}],
            "field_errors": {"editables.0": "Unknown field: seed_exclude"},
        }
        succeeded = {"ok": True}
        start = mock.Mock(side_effect=[refused, succeeded])
        composite = SimpleNamespace(start_run=start)
        result = bridge.start_task(composite, "api", task=task, key="key", settings={}, dry_run=False)
        self.assertEqual(result, {"ok": True, "omitted_editable_fields": ["seed_exclude"]})
        legacy = start.call_args.kwargs
        self.assertEqual(legacy["key"], "key")
        editable, = legacy["task"]["editables"]
        self.assertEqual(editable["path"], str(ROOT))
        self.assertNotIn("seed_exclude", editable)

        start.reset_mock(side_effect=True)
        start.return_value = {**refused, "steps": [{"step": "startup", "ok": False}]}
        bridge.start_task(composite, "api", task=task, key="key", settings={}, dry_run=False)
        self.assertEqual(start.call_count, 1)

    def test_score_only_arms_use_native_batch_or_idempotent_score_submissions(self):
        arms = [{"arm": name, "files": {bridge.SCORE_SUBJECT: name}} for name in ("stock", "candidate")]
        native = mock.Mock(return_value={"ok": True})
        registration = {"experiment_id": "experiment"}
        common = dict(key="eval", arms=arms, experiment=registration)
        result = bridge.submit_eval_arms(SimpleNamespace(submit_eval_arms=native), "api", "run", "gen", **common)
        self.assertTrue(result["ok"])
        for arm in native.call_args.kwargs["arms"]:
            self.assertEqual(arm["job_role"], "score")
            self.assertEqual(arm["idea"]["params"], {"arm": arm["arm"], "experiment_id": "experiment"})

        submit = mock.Mock(return_value={"ok": True})
        result = bridge.submit_eval_arms(SimpleNamespace(submit_experiment=submit), "api", "run", "gen", **common)
        self.assertEqual([arm["arm"] for arm in result["submitted_arms"]], ["stock", "candidate"])
        first, second = [call.kwargs for call in submit.call_args_list]
        self.assertEqual((first["experiment"], second["experiment"]), (registration, None))
        self.assertEqual((first["key"], second["key"]), ("eval:arm:stock", "eval:arm:candidate"))
        for body in (first, second):
            self.assertEqual(body["job_role"], "score")
            self.assertNotIn("pre_stages", body)

    def test_per_query_native_batch_and_legacy_cohorts(self):
        rows = [{"id": "a", "family": "ridge", "points": 1}, {"id": "b", "family": "open", "points": 0.5}]
        common = dict(node_id=7, action_id="query", rows=rows, metrics={"points": "max"})
        native = mock.Mock(return_value={"ok": True})
        bridge.upload_per_query_slices(SimpleNamespace(upload_per_query_slices=native), "api", "run", "gen", **common)
        native.assert_called_once()
        self.assertEqual(native.call_args.kwargs["slice_key"], "family")
        self.assertIs(native.call_args.kwargs["rows"], rows)

        uploads = {}

        def upload(*args, path, test_label, action_id, **kwargs):
            self.assertEqual(action_id, f"query:{test_label}")
            uploads[test_label] = json.loads(Path(path).read_text(encoding="utf-8"))
            return {"status": 201}

        result = bridge.upload_per_query_slices(
            SimpleNamespace(upload_per_query=upload), "api", "run", "gen", **common,
        )
        self.assertEqual(result["uploaded_slices"], ["all", "ridge", "open"])
        self.assertEqual(uploads, {
            "all": {"id": ["a", "b"], "points": [1.0, 0.5]},
            "ridge": {"id": ["a"], "points": [1.0]},
            "open": {"id": ["b"], "points": [0.5]},
        })

    def test_stop_targets_only_the_confirmed_active_attempt(self):
        body = {"run_generation": "g1", "attempt": 2, "activity": {"status": "evaluating"}}
        api = mock.Mock()
        api.request.return_value = {"status": 200, "body": body}
        stop = mock.Mock(return_value={"steps": [
            {"step": "abort", "ok": True, "status": "succeeded", "id": "cmd_stop"},
        ]})
        composite = SimpleNamespace(stop_node=stop)
        stop_args = {"node_id": 7, "attempt": 2, "key": "original"}
        result = bridge.stop_active_attempt(composite, api, "rts", "g1", **stop_args)
        self.assertEqual(result["command"], "cmd_stop")
        self.assertEqual(result["command_status"], "succeeded")
        stop.assert_called_once_with(
            api, "rts", "g1", node_id=7, generation=2, key="original",
            reason="Остановка из лаборатории RTS Vox",
        )
        api.request.assert_called_once_with("GET", "/api/runs/rts/nodes/7?expected_generation=g1")
        stop.reset_mock()
        body["attempt"] = 3
        self.assertFalse(bridge.stop_active_attempt(composite, api, "rts", "g1", **stop_args)["ok"])
        body["attempt"] = 2
        body["activity"]["status"] = "queued"
        self.assertFalse(bridge.stop_active_attempt(composite, api, "rts", "g1", **stop_args)["ok"])
        stop.assert_not_called()

    def test_finalize_uses_flat_report_or_supplies_legacy_overview(self):
        report = {"summary": "Result", "objective": "Compare", "key_findings": ["Finding"]}
        finalize = mock.Mock()
        finish = mock.Mock()
        bridge.finalize_campaign(SimpleNamespace(finalize_campaign=finalize), "api", "run", "gen", key="end", report=report)
        self.assertIs(finalize.call_args.kwargs["report"], report)
        bridge.finalize_campaign(SimpleNamespace(finish_run=finish), "api", "run", "gen", key="end", report=report)
        self.assertEqual(finish.call_args.kwargs["report"]["campaign_overview"], report)

    def test_wait_uses_the_detected_cli_and_preserves_a_failed_receipt(self):
        directory = Path("some run")
        for help_text, args in (
            ("--run-dir --target", ["--run-dir", str(directory), "--target", "7"]),
            ("--node", [str(directory), "--node", "7"]),
        ):
            receipt = {"timed_out": True}
            replies = [
                subprocess.CompletedProcess([], 0, stdout=help_text),
                subprocess.CompletedProcess([], 1, stdout=json.dumps(receipt)),
            ]
            with mock.patch.object(bridge.subprocess, "run", side_effect=replies) as run:
                self.assertEqual(bridge.wait_for_looplab(directory, "7"), (receipt, 1))
            self.assertEqual([call.args[0] for call in run.call_args_list], [
                ["looplab", "wait", "--help"], ["looplab", "wait", *args],
            ])


class LoopLabFitTests(unittest.TestCase):
    def test_looplab_retry_preserves_previous_run_and_keeps_model_path(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = (Path(temporary) / "campaign" / "nodes" / "node_0").resolve()
            root.mkdir(parents=True)
            config = root / "experiment.json"
            config.write_text(json.dumps({"trainer": "battle"}))
            worker = bridge.worker_path(root, engine.load_catalog()["battle"])
            worker.write_text("fixed worker")
            args = argparse.Namespace(experiment=config, worker=None)
            marker = root / ".looplab-metrics-attempt.json"

            def fake_run(command, cwd, check, env):
                run = root / "ml-run"
                run.mkdir()
                metadata = json.loads(env["RTS_ML_LOOPLAB_METADATA"])
                (run / "looplab.json").write_text(json.dumps(metadata), encoding="utf-8")
                (run / "model.ron").write_text(str(metadata["attempt"]), encoding="utf-8")
                return subprocess.CompletedProcess(command, 0)

            with mock.patch.object(Path, "cwd", return_value=root), mock.patch.dict(
                os.environ, {"LOOPLAB_EVAL_WORKDIR": str(root)}
            ), mock.patch.object(bridge.subprocess, "run", side_effect=fake_run) as trainer:
                marker.write_text('{"attempt":0}', encoding="utf-8")
                self.assertEqual(bridge.fit(args)["model"], "ml-run/model.ron")
                marker.write_text('{"attempt":1}', encoding="utf-8")
                self.assertEqual(bridge.fit(args)["model"], "ml-run/model.ron")
                with self.assertRaises(engine.ExperimentError):
                    bridge.fit(args)
                self.assertEqual(trainer.call_count, 2)
            self.assertEqual((root / "ml-run-attempt-0" / "model.ron").read_text(), "0")
            self.assertEqual((root / "ml-run" / "model.ron").read_text(), "1")

    def test_named_editable_fits_with_the_workspace_worker_and_publishes_to_the_workspace(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = (Path(temporary) / "campaign" / "nodes" / "node_10").resolve()
            root.mkdir(parents=True)
            repo = root / bridge.EDITABLE_NAME
            repo.mkdir()
            config = repo / bridge.EXPERIMENT_FILE
            config.write_text(json.dumps({"trainer": "battle"}))
            args = argparse.Namespace(experiment=config, worker=None)
            worker = bridge.worker_path(root, engine.load_catalog()["battle"])
            worker.write_text("fixed worker")

            def fake_run(command, cwd, check, env=None):
                self.assertEqual(cwd, repo)
                metadata = json.loads(env["RTS_ML_LOOPLAB_METADATA"])
                self.assertEqual((metadata["campaign"], metadata["node"]), ("campaign", 10))
                self.assertEqual(Path(command[1]), repo / "scripts" / "ml-lab.py")
                self.assertEqual(Path(command[command.index("--worker") + 1]), worker)
                run_dir = Path(command[command.index("--run-dir") + 1])
                self.assertEqual(run_dir, root / "ml-run")
                run_dir.mkdir()
                (run_dir / "model.ron").write_text("model")
                return subprocess.CompletedProcess(command, 0)

            with mock.patch.object(Path, "cwd", return_value=root), mock.patch.object(
                bridge.subprocess, "run", side_effect=fake_run,
            ):
                result = bridge.fit(args, Path(bridge.EDITABLE_NAME))
            self.assertEqual(result["model"], "ml-run/model.ron")

    def test_fit_runs_once_inside_the_candidate_workdir(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = root / "experiment.json"
            config.write_text(json.dumps({"trainer": "battle", "parameters": {"generations": 0}}))
            args = argparse.Namespace(experiment=config, worker=Path("worker.exe"))

            def fake_run(command, cwd, check, env=None):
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

            def fake_run(command, cwd, check, env=None):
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
            publish_replays=False,
            base_ron=root / "base.ron",
            arena_seed=None,
            variants=1,
            threads=2,
        )

    def test_portable_replay_manifest_binds_pairs_to_the_held_out_measurement(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Path(temporary)
            staging = workspace / "staging"
            staging.mkdir()
            report = workspace / "scores.csv"
            report.write_text(
                "split,arena,side,win,score\nTRAIN,Training,Allied,1,1.00\n"
                "HOLDOUT,Ridge,Allied,1,100.00\nHOLDOUT,Ridge,Enemy,-1,-50.00\n",
                encoding="utf-8",
            )
            for side in ("Allied", "Enemy"):
                (staging / f"{side}.rtsr").write_bytes(b"RTSLAB01" + side.encode().ljust(40, b" ") + bytes(8))
            producer = {"worker_sha256": "worker", "model_sha256": "model"}
            publication_id, manifest_sha256 = host.publish_replays(workspace, staging, report, producer, 42)
            portable = workspace / "looplab-artifacts.json"
            sealed = workspace / "replays" / "manifests" / f"{publication_id}.json"
            self.assertEqual(sealed.read_bytes(), portable.read_bytes())
            self.assertEqual(host.digest(sealed), manifest_sha256)
            payload = json.loads(portable.read_bytes())
            self.assertEqual(payload["publication_id"], publication_id)
            self.assertEqual(payload["producer"], producer)
            for entry, result in zip(payload["artifacts"], (1, -1)):
                self.assertEqual(entry["format"], "rts-vox/rtslab01")
                self.assertEqual(entry["scope"]["arena"], "Ridge")
                self.assertEqual(entry["scope"]["seed"], 42)
                self.assertEqual(entry["metrics"]["win"], result)
                self.assertEqual(host.digest(workspace / entry["path"]), entry["sha256"])
                self.assertEqual(entry["wire_checksum"], "0000000000000000")

    def test_incomplete_replay_pair_does_not_publish_a_manifest(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Path(temporary)
            staging = workspace / "staging"
            staging.mkdir()
            report = workspace / "scores.csv"
            report.write_text("split,arena,side,win,score\nHOLDOUT,Ridge,Allied,1,100.00\n", encoding="utf-8")
            for side in ("Allied", "Enemy"):
                (staging / f"{side}.rtsr").write_bytes(b"RTSLAB01" + bytes(40))
            self.assertIsNone(host.publish_replays(workspace, staging, report, {}, 42))
            self.assertFalse((workspace / "looplab-artifacts.json").exists())
            self.assertTrue((staging / "Allied.rtsr").is_file())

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
                    ] + (["--engine-courses"] if getattr(args, "engine_courses", False) else []),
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

            args.engine_courses = True
            with mock.patch("ml_lab_host_score.subprocess.run", side_effect=fake_run):
                with self.assertRaisesRegex(ValueError, "без зачётных трасс"):
                    host.score(args)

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
