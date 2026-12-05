import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import ml_lab_engine as engine


ROOT = Path(__file__).resolve().parent.parent


class ExperimentSchemaTests(unittest.TestCase):
    def setUp(self):
        self.catalog = engine.load_catalog()

    def test_scalar_generations_expand_to_the_selected_profile_phases(self):
        resolved = engine.normalize_experiment(
            {"trainer": "walking", "parameters": {"generations": 3}}, self.catalog
        )
        self.assertEqual(resolved["parameters"]["generations"], [3, 3, 3])
        self.assertEqual(resolved["parameters"]["epochs"], 12)
        self.assertEqual(resolved["parameters"]["threads"], 2)

    def test_thread_budget_accepts_64_and_preserves_a_small_default(self):
        for trainer in self.catalog:
            spec = {"trainer": trainer, "parameters": {"threads": 64}}
            with self.subTest(trainer=trainer):
                self.assertEqual(engine.normalize_experiment(spec, self.catalog)["parameters"]["threads"], 64)
                spec["parameters"]["threads"] = 65
                with self.assertRaises(engine.ExperimentError):
                    engine.normalize_experiment(spec, self.catalog)

    def test_walking_passes_game_courses_by_default_and_respects_opt_out(self):
        entry = self.catalog["walking"]
        for parameters, scored in [({}, True), ({"engine_courses": False}, False)]:
            resolved = engine.normalize_experiment({"trainer": "walking", "parameters": parameters}, self.catalog)
            command = engine.command_for(resolved, entry, Path("run"), Path("worker"), None, python="python")
            self.assertEqual("--engine-courses" in command, scored)

    def test_generic_catalog_options_construct_a_command_without_runner_branches(self):
        entry = {
            "id": "custom",
            "budget_limits": self.catalog["walking"]["budget_limits"],
            "script": "custom_trainer.py",
            "worker": "custom_worker",
            "seed": 7,
            "quick": {"epochs": 2, "generations": [1, 1], "population": 4},
            "full": {"epochs": 50, "generations": [8, 4], "population": 16},
            "cli": {
                "run_dir": "--report-dir",
                "threads": "--jobs",
                "epochs": "--epochs",
                "population": "--population",
                "generations": ["--warm-gens", "--joint-gens"],
                "base": "--initial-weights",
            },
            "options": [
                {"id": "learning_rate", "kind": "number", "flag": "--learning-rate",
                 "min": 0.0001, "max": 2.0, "default": 0.1},
                {"id": "mode", "kind": "choice", "choices": ["solo", "league"],
                 "flag": "--mode", "default": "solo", "emit_default": True},
                {"id": "cache", "kind": "boolean", "flag": "--cache",
                 "false_flag": "--no-cache", "default": True},
                {"id": "trainer_default", "kind": "number", "flag": "--trainer-default",
                 "default": 1.25},
            ],
        }
        catalog = {**self.catalog, "custom": entry}
        resolved = engine.normalize_experiment(
            {
                "schema": 1,
                "trainer": "custom",
                "profile": "full",
                "parameters": {
                    "generations": [3, 2],
                    "learning_rate": 0.25,
                    "cache": False,
                    "base_ron": "data/base.ron",
                },
            },
            catalog,
        )
        command = engine.command_for(
            resolved, entry, Path("run"), Path("worker"), Path("run/base.ron"), python="python"
        )
        self.assertEqual(command[:3], ["python", "-u", str(ROOT / "scripts/custom_trainer.py")])
        for expected in (
            "--epochs", "50", "--population", "16", "--warm-gens", "3", "--joint-gens", "2",
            "--learning-rate", "0.25", "--mode", "solo", "--no-cache", "--initial-weights",
        ):
            self.assertIn(expected, command)
        self.assertNotIn("--cache", command)
        self.assertNotIn("--trainer-default", command)

    def test_invalid_values_are_rejected_before_a_run_directory_is_created(self):
        invalid = [
            {"trainer": "missing"},
            {"trainer": "walking", "schema": 2},
            {"trainer": "walking", "parameters": {"unknown": 1}},
            {"trainer": "walking", "parameters": {"epochs": 0}},
            {"trainer": "walking", "parameters": {"generations": [1, 2]}},
            {"trainer": "walking", "parameters": {"population": True}},
            {"trainer": "battle", "parameters": {"base_ron": "data/base.ron"}},
            {"trainer": "walking", "parameters": {"tune_motor": True}},
        ]
        for spec in invalid:
            with self.subTest(spec=spec), self.assertRaises(engine.ExperimentError):
                engine.normalize_experiment(spec, self.catalog)

    def test_set_values_use_catalog_types(self):
        entry = {
            "options": [
                {"id": "learning_rate", "kind": "number"},
                {"id": "cache", "kind": "boolean"},
            ]
        }
        self.assertEqual(engine.parse_assignment("learning_rate=0.2", entry), ("learning_rate", 0.2))
        self.assertEqual(engine.parse_assignment("cache=no", entry), ("cache", False))
        self.assertEqual(engine.parse_assignment("generations=[1,2,0]", entry),
                         ("generations", [1, 2, 0]))
        with self.assertRaises(engine.ExperimentError):
            engine.parse_assignment("cache=perhaps", entry)

    def test_battle_advanced_policy_and_seeded_dual_deployment_are_valid(self):
        resolved = engine.normalize_experiment(
            {"trainer": "battle", "parameters": {
                "policy_version": 17, "deployment": "both", "arena_seed": 42,
            }},
            self.catalog,
        )
        self.assertEqual(resolved["parameters"]["policy_version"], 17)
        self.assertEqual(resolved["parameters"]["deployment"], "both")

    def test_battle_seeded_arena_options_require_their_seed(self):
        for parameters in (
            {"deployment": "approach"},
            {"deployment": "both"},
            {"selection": "worst-family"},
            {"arena_family": "ridge"},
        ):
            with self.subTest(parameters=parameters), self.assertRaises(engine.ExperimentError):
                engine.normalize_experiment(
                    {"trainer": "battle", "parameters": parameters}, self.catalog
                )

    def test_battle_path_lists_repeat_flags_and_require_a_start_model(self):
        for parameters in (
            {"target_pairs": ["pairs.tsv"]},
            {"maneuver_trials": ["moves.tsv"]},
            {"pair_distill_maneuvers": True},
            {"pair_runtime_costs": True},
        ):
            with self.subTest(parameters=parameters), self.assertRaises(engine.ExperimentError):
                engine.normalize_experiment(
                    {"trainer": "battle", "parameters": parameters}, self.catalog
                )
        resolved = engine.normalize_experiment(
            {"trainer": "battle", "parameters": {
                "start_ron": "data/battle-ai-ml.ron",
                "target_pairs": ["a.tsv", "b.tsv"],
                "maneuver_trials": ["moves.tsv"],
                "pair_distill_maneuvers": True,
                "pair_runtime_costs": True,
            }},
            self.catalog,
        )
        command = engine.command_for(
            resolved, self.catalog["battle"], Path("run"), Path("worker"), python="python"
        )
        self.assertEqual(command.count("--target-pairs"), 2)
        for path in ("a.tsv", "b.tsv"):
            index = command.index(path)
            self.assertEqual(command[index - 1], "--target-pairs")
        self.assertEqual(command[command.index("--maneuver-trials") + 1], "moves.tsv")
        self.assertIn("--pair-distill-maneuvers", command)
        self.assertIn("--pair-runtime-costs", command)

    def test_fit_only_requires_zero_generations(self):
        valid = engine.normalize_experiment(
            {"trainer": "battle", "parameters": {"fit_only": True, "generations": 0}},
            self.catalog,
        )
        self.assertEqual(valid["parameters"]["generations"], [0])
        with self.assertRaises(engine.ExperimentError):
            engine.normalize_experiment(
                {"trainer": "battle", "parameters": {"fit_only": True}}, self.catalog
            )

    def test_duplicate_parameter_ids_are_rejected_when_loading_the_catalog(self):
        entry = dict(self.catalog["walking"])
        entry["options"] = [*entry["options"], entry["options"][0]]
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "catalog.json"
            path.write_text(json.dumps([entry]), encoding="utf-8")
            with self.assertRaises(engine.ExperimentError):
                engine.load_catalog(path)

    def test_cli_loads_an_experiment_and_dry_run_has_no_side_effects(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = root / "experiment.json"
            run_dir = root / "must-not-exist"
            config.write_text(json.dumps({
                "schema": 1,
                "trainer": "walking",
                "profile": "quick",
                "name": "schema smoke",
                "parameters": {"generations": [2, 1, 0], "population": 4, "threads": 1},
            }), encoding="utf-8")
            result = subprocess.run(
                [sys.executable, str(ROOT / "scripts/ml-lab.py"), "run",
                 "--experiment", str(config), "--set", "epochs=3",
                 "--run-dir", str(run_dir), "--dry-run"],
                cwd=ROOT, text=True, encoding="utf-8", capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            resolved = json.loads(result.stdout)
            self.assertEqual(resolved["name"], "schema smoke")
            self.assertEqual(resolved["parameters"]["epochs"], 3)
            self.assertEqual(resolved["parameters"]["generations"], [2, 1, 0])
            self.assertFalse(run_dir.exists())
            command = resolved["command"]
            self.assertEqual(command[command.index("--cma-gens-intact") + 1], "2")
            self.assertEqual(command[command.index("--cma-gens-damaged") + 1], "1")
            self.assertEqual(command[command.index("--cma-gens-joint") + 1], "0")


if __name__ == "__main__":
    unittest.main()
