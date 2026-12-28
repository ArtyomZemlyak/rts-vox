"""Runner guards: a green exit code alone is not evidence of a test."""
import importlib.util
import json
from pathlib import Path
import unittest
import tempfile
import subprocess
import sys
from unittest import mock
from argparse import Namespace

spec = importlib.util.spec_from_file_location("fast", Path(__file__).with_name("test-fast.py"))
fast = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fast)


class SelectionTests(unittest.TestCase):
    def test_patched_engine_sources_invalidate_binary_stamp(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(fast, "ROOT", Path(folder)):
            for name in ("Cargo.toml", "Cargo.lock", "scripts/cargo-local.ps1"):
                path = fast.ROOT / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"fixture")
            initial = fast.source_hash()
            for name in ("bevy_pbr/src/render/pbr.wgsl", "bevy_core_pipeline/src/lib.rs", "bevy_pbr/Cargo.toml"):
                path = fast.ROOT / "patches" / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"first")
                before = fast.source_hash()
                self.assertNotEqual(initial, before)
                path.write_bytes(b"second")
                changed = fast.source_hash()
                self.assertNotEqual(before, changed)
                initial = changed
            ignored = fast.ROOT / "patches/bevy_pbr/target/cache.rs"
            ignored.parent.mkdir()
            ignored.write_bytes(b"generated")
            self.assertEqual(initial, fast.source_hash())

    def test_background_limits_respect_parent_and_never_raise_idle_priority(self):
        for allowed in (1, 2, 0x05, 0x06, 0xc0, 0xff, 1 << 41):
            priority, mask = fast.background_limits(0x40, allowed)
            self.assertEqual(priority, 0x40)
            self.assertEqual(mask & ~allowed, 0)
            self.assertGreater(mask, 0)
            self.assertLessEqual(mask.bit_count(), 2)
        self.assertEqual(fast.background_limits(0x20, 0xff), (0x4000, 5))
        self.assertEqual(fast.background_limits(0x40, 0xc0), (0x40, 0xc0))
        for bad in ((0, 1), (0x20, 0)):
            with self.assertRaises(RuntimeError):
                fast.background_limits(*bad)

    def test_vxm_bytes_invalidate_source_hash(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(fast, "ROOT", Path(folder)):
            for name in ("Cargo.toml", "Cargo.lock", "scripts/cargo-local.ps1", "data/fleet/model.vxm"):
                p = fast.ROOT / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_bytes(b"first")
            before = fast.source_hash()
            p.write_bytes(b"other")
            self.assertNotEqual(before, fast.source_hash())


    def test_changed_binary_fails_before_creating_any_pass_proof(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "fixture.exe"
            binary.write_bytes(b"original")
            args = Namespace(out=root / "result", package="fx", target="lib", filters=["a"],
                             suite=None, no_build=False, reuse_passed=False, list=False,
                             build_timeout=5, timeout=5)
            def fake_run(command, log, timeout, env):
                if "--no-run" in command:
                    return 0, .01, json.dumps(dict(reason="compiler-artifact", executable=str(binary), profile=dict(test=True)))
                if "--list" in command:
                    return 0, .01, "a: test\n"
                binary.write_bytes(b"replacement")
                return 0, .01, "test a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;"
            with mock.patch.object(fast, "ROOT", root), mock.patch.object(fast, "source_hash", return_value="stable"), \
                    mock.patch.object(fast, "background_environment", return_value={}), \
                    mock.patch.object(fast, "run", side_effect=fake_run):
                self.assertEqual(fast.execute(args), 1)
            self.assertFalse((root / "target/fast-test-index/fx-lib-passed.json").exists())
            report = json.loads((args.out / "test-index.json").read_text())
            self.assertIn("changed during test execution", report["error"])

    def test_failed_test_log_preserves_unicode_without_masking_failure(self):
        import io
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "fixture.exe"
            binary.write_bytes(b"original")
            args = Namespace(out=root / "result", package="fx", target="lib", filters=["a"],
                             suite=None, no_build=False, reuse_passed=False, list=False,
                             build_timeout=5, timeout=5)
            def fake_run(command, log, timeout, env):
                if "--no-run" in command:
                    return 0, .01, json.dumps(dict(reason="compiler-artifact", executable=str(binary), profile=dict(test=True)))
                if "--list" in command:
                    return 0, .01, "a: test\n"
                return 101, .01, "test a ... FAILED\nНужен хотя бы один свой и один вражеский юнит\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;"
            with mock.patch.object(fast, "ROOT", root), mock.patch.object(fast, "source_hash", return_value="stable"), \
                    mock.patch.object(fast, "background_environment", return_value={}), \
                    mock.patch.object(fast, "run", side_effect=fake_run), \
                    mock.patch.object(sys, "stdout", new=io.TextIOWrapper(io.BytesIO(), encoding="utf-8")) as out:
                self.assertEqual(fast.execute(args), 1)
                out.flush()
                self.assertIn("Нужен хотя бы один свой и один вражеский юнит", out.buffer.getvalue().decode("utf-8"))
            report = json.loads((args.out / "test-index.json").read_text())
            self.assertFalse(report["success"])
            self.assertEqual(report["results"][0]["failed"], 1)
            self.assertIn("Tests failed", report["error"])

    def test_suite_merge_builds_each_target_once_and_keeps_all_filters(self):
        entries = fast.suite_entries(["movement-quick", "smoke", "ml-ui", "movement-quick"])
        targets = [(package, target) for package, target, _, _ in entries]
        self.assertEqual(len(targets), len(set(targets)))
        self.assertIn("training::", dict(zip(targets, (filters for _, _, filters, _ in entries)))[("render", "bin:blast")])
        self.assertEqual(entries[0][0:2], ("sim-core", "lib"))
        self.assertEqual(entries[0][2].count("gait::tests::"), 1)
        self.assertIn("walkers_keep_moving_across_small_reclaim_and_a_new_crater", entries[0][2])

        self.assertIn("tracked_recovery_", entries[0][2])

    def test_both_movement_suites_keep_the_external_impulse_checks(self):
        for name in ("movement-quick", "movement"):
            filters = fast.suite_entries([name])[0][2]
            self.assertEqual(filters.count("tracked_motor_gain_does_not_spend_external_momentum"), 1)
            self.assertEqual(filters.count("a_burst_beside_a_parked_tank_shoves_and_rocks_it"), 1)
            self.assertEqual(filters.count("a_concrete_wall_spends_the_shove_without_a_hull_contact"), 1)

    def test_hull_impulse_covers_both_pitches_and_contact_replay(self):
        entries = fast.suite_entries(["hull-impulse", "hull-impulse"])
        self.assertEqual(len(entries), 2)
        groups = {(p, t, f): names for p, t, names, f in entries}
        names = groups["sim-core", "lib", ()]
        self.assertEqual(names, groups["sim-core", "lib", ("foundry",)])
        self.assertEqual(len(names), len(set(names)))
        self.assertIn("hull_pressure_uses_body_volume_for_equal_regions_and_preserves_point_samples", names)
        self.assertIn("a_shell_beside_a_target_shoves_it_and_the_snapshot_keeps_the_shove", names)
        self.assertIn("blast_shove_reaches_the_next_tank_and_replays_after_a_snapshot", names)
        self.assertIn("head_on_driving_contact_is_slot_independent", names)

    def test_expedition_checks_orders_in_both_catalogues_and_the_client(self):
        suite = fast.suite_entries(["expedition"])
        groups = {(p, t, f): names for p, t, names, f in suite}
        self.assertIn("expedition::tests::", groups["sim-core", "lib", ()])
        self.assertEqual(groups["sim-core", "lib", ()], groups["sim-core", "lib", ("foundry",)])
        self.assertIn("expedition_", groups["render", "bin:blast", ()])

    def test_railway_runs_the_same_transactions_with_both_catalogs(self):
        entries = fast.suite_entries(["railway", "railway", "ui-animation"])
        groups = {(p, t, f): names for p, t, names, f in entries}
        self.assertEqual(len(entries), len(groups))
        classic = groups["sim-core", "lib", ()]
        self.assertEqual(classic, groups["sim-core", "lib", ("foundry",)])
        self.assertIn("rail_command_checkpoint_tests::", classic)
        self.assertIn("rail_placement_tests::", classic)
        self.assertIn("rail::clearance::", classic)
        self.assertIn("rail_preview_grades_keep_the_parent_ramp_on_both_sides_of_a_switch", classic)
        self.assertIn("rail::controls::", groups["render", "bin:blast", ()])
        self.assertIn("rail_shell_", groups["render", "bin:blast", ()])
        self.assertIn("survey_disc::", classic)
        self.assertEqual(groups["render", "bin:blast", ()].count("rail::tests::"), 1)
        self.assertIn("ui_motion::", groups["render", "bin:blast", ()])
        self.assertIn("probe_with_underpass_ref", groups["nav", "lib", ()])
        self.assertIn("coarse_search_underpass", groups["nav", "lib", ()])
        self.assertIn("lower_floor_clearance", groups["voxel", "lib", ()])

    def test_walking_tiered_suites_exist_and_merge_without_duplicates(self):
        self.assertEqual(
            fast.SUITES["walking-render"],
            [("render", "lib", ["gait::tests::"]),
             ("render", "bin:blast", ["hermite_curved_turn", "subtick_foot_swing_arc"])],
        )
        self.assertEqual(
            fast.SUITES["walking-surfaces"],
            [("sim-core", "lib", ["all_walkers_traverse_forest_hills_and_craters_smoothly",
                                  "all_walkers_traverse_all_12_surfaces_smoothly"])],
        )
        self.assertIn("walking-gate", fast.SUITES)
        component_suites = [
            "movement-quick", "supports", "walking-blasts",
            "walking-render", "walking-surfaces", "architecture",
        ]
        gate_entries = fast.suite_entries(["walking-gate"])
        manual_merged = fast.suite_entries(component_suites)
        self.assertEqual(gate_entries, manual_merged)
        seen_targets = set()
        for package, target, filters, _ in gate_entries:
            self.assertNotIn((package, target), seen_targets)
            seen_targets.add((package, target))
            self.assertEqual(len(filters), len(set(filters)), f"Duplicate filter in {package}:{target}")
        # Merging walking-gate with one of its constituent suites remains duplicate-free.
        combined = fast.suite_entries(["walking-gate", "walking-render", "walking-surfaces"])
        self.assertEqual(combined, gate_entries)

    def test_long_command_checks_native_inventory_and_preserves_every_skip(self):
        names = [f"render::long_name_{i:04d}_" + "путь" * 11 for i in range(600)]
        root = Path("test binary.exe")
        listing = "".join(name + ": test\n" for name in reversed(names))
        with mock.patch.object(fast, "run", return_value=(0, 0.1, listing)) as probe:
            args = fast.test_command(root, names, ["render::"], {"heavy"}, Path("log"), {})
            self.assertEqual(args, [str(root), "--test-threads=1", "--skip=heavy", "--", "render::"])
            self.assertEqual(probe.call_args.args[0],
                             [str(root), "--list", "--format", "terse", *args[1:]])
            self.assertEqual(fast.test_command(root, names, [""], set(), Path("log"), {}),
                             [str(root), "--test-threads=1"])
        for bad in (listing.split("\n", 1)[1], listing + names[0] + ": test\n",
                    listing + "unexpected: benchmark\n", listing.replace(names[3], "swapped")):
            with mock.patch.object(fast, "run", return_value=(0, 0.1, bad)):
                with self.assertRaisesRegex(ValueError, "did not enumerate exactly"):
                    fast.test_command(root, names, ["render::"], set(), Path("log"), {})

    def test_command_counts_quoted_utf16_units_and_nul_not_python_characters(self):
        names = ["world::" + "\U0001F332" * 85]
        root = Path("test binary")
        exact = [str(root), "--exact", *names, "--test-threads=1"]
        limit = len(subprocess.list2cmdline(exact).encode("utf-16-le")) // 2 + 1
        with mock.patch.object(fast, "run", return_value=(0, 0, names[0]+": test\n")) as probe:
            self.assertEqual(fast.test_command(root, names, ["world"], set(), Path("log"), {}, limit), exact)
            probe.assert_not_called()
            self.assertNotEqual(fast.test_command(root, names, ["world"], set(), Path("log"), {}, limit-1), exact)
            self.assertEqual(probe.call_count, 1)
            with self.assertRaisesRegex(ValueError, "command line limit"):
                fast.test_command(root, names, names, set(), Path("log"), {}, 50)
            self.assertEqual(probe.call_count, 1)

    def test_same_counts_cannot_hide_wrong_duplicate_or_inconsistent_tests(self):
        good = "test a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored;"
        self.assertEqual(fast.completed_tests(good, ["a", "b"])["passed"], 2)
        for bad in [good.replace("test b", "test c"), good.replace("test b", "test a"),
                    good.replace("test a ... ok", "test a ... FAILED")]:
            with self.assertRaises(ValueError):
                fast.completed_tests(bad, ["a", "b"])

    def test_validation_slot_excludes_another_process_and_releases_on_error(self):
        code = """import importlib.util,sys,pathlib
s=importlib.util.spec_from_file_location('fast',sys.argv[2]);f=importlib.util.module_from_spec(s);s.loader.exec_module(f)
f.ROOT=pathlib.Path(sys.argv[1])
try:
 with f.validation_slot(): pass
except RuntimeError: sys.exit(6)
"""
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(fast, "ROOT", Path(folder)):
            def child():
                return subprocess.run([sys.executable, "-c", code, folder, str(Path(fast.__file__).resolve())],
                                      capture_output=True, timeout=10, creationflags=subprocess.CREATE_NO_WINDOW if sys.platform == "win32" else 0).returncode
            with self.assertRaisesRegex(ValueError, "intentional"):
                with fast.validation_slot():
                    self.assertEqual(child(), 6)
                    raise ValueError("intentional")
            self.assertEqual(child(), 0)

    def test_runtime_file_and_preview_tests_never_reuse_pure_sim_passes(self):
        self.assertTrue(fast.pure_test_selection("sim-core", "lib", ["gait::tests::a"]))
        self.assertFalse(fast.pure_test_selection("sim-core", "lib", ["gait::tests::a", "blast::felling_front_tests::reads_snapshot"]))
        self.assertFalse(fast.pure_test_selection("harness", "test:docs", ["docs"]))
        self.assertFalse(fast.pure_test_selection("modding", "lib", ["loads_runtime_file"]))

    def test_literal_compile_inputs_invalidate_cache_but_unrelated_docs_do_not(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name in ("Cargo.toml", "Cargo.lock", "scripts/cargo-local.ps1", "crates/x/src/lib.rs", "docs/canon.md", "crates/x/src/a.wgsl"):
                p = root / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text("a", encoding="utf-8")
            (root / "crates/x/src/lib.rs").write_text('include_str!(\n"../../../docs/canon.md"\n); include_bytes!("a.wgsl");', encoding="utf-8")
            with mock.patch.object(fast, "ROOT", root):
                before = fast.source_hash()
                (root / "docs/notes.md").write_text("notes")
                self.assertEqual(before, fast.source_hash())
                (root / "docs/canon.md").write_text("b")
                changed = fast.source_hash()
                self.assertNotEqual(before, changed)
                (root / "crates/x/src/a.wgsl").write_text("b")
                after_wgsl = fast.source_hash()
                self.assertNotEqual(changed, after_wgsl)

    def test_macro_included_rgba_icon_invalidates_no_build_stamp_and_updates_on_rebuild(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name in ("Cargo.toml", "Cargo.lock", "scripts/cargo-local.ps1"):
                p = root / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text("a", encoding="utf-8")
            rs = root / "crates/render/src/ui.rs"
            rs.parent.mkdir(parents=True, exist_ok=True)
            rs.write_text(
                'macro_rules! icon { ($n:expr) => { include_bytes!(concat!("../../../data/ui/icons/large/", $n, ".rgba")) }; }\n'
                'const RAD: &[u8] = icon!("radiation");\n',
                encoding="utf-8",
            )
            rgba = root / "data/ui/icons/large/radiation.rgba"
            rgba.parent.mkdir(parents=True, exist_ok=True)
            rgba.write_bytes(b"\x01\x02\x03\x04")
            binary = root / "target/sim-test/deps/render-test.exe"
            binary.parent.mkdir(parents=True, exist_ok=True)
            binary.write_bytes(b"compiled-v1")

            def fake_run(command, log, timeout, env):
                if "--no-run" in command:
                    binary.write_bytes(b"compiled-" + rgba.read_bytes())
                    return 0, 0.01, json.dumps(dict(reason="compiler-artifact", executable=str(binary), profile=dict(test=True)))
                if "--list" in command:
                    return 0, 0.01, "icon_test: test\n"
                return 0, 0.01, "test icon_test ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;"

            with mock.patch.object(fast, "ROOT", root), \
                    mock.patch.object(fast, "background_environment", return_value={}), \
                    mock.patch.object(fast, "run", side_effect=fake_run):
                h_before = fast.source_hash()
                build_args = Namespace(out=root / "out1", package="render", target="lib", filters=["icon_test"],
                                       suite=None, no_build=False, reuse_passed=False, list=False,
                                       build_timeout=5, timeout=5)
                self.assertEqual(fast.execute(build_args), 0)

                # Mutate 1 byte in macro-only .rgba asset: source_hash changes and --no-build rejects stale stamp.
                rgba.write_bytes(b"\x01\x02\x03\xFF")
                h_after = fast.source_hash()
                self.assertNotEqual(h_before, h_after)

                nobuild_args = Namespace(out=root / "out2", package="render", target="lib", filters=["icon_test"],
                                         suite=None, no_build=True, reuse_passed=False, list=False,
                                         build_timeout=5, timeout=5)
                self.assertEqual(fast.execute(nobuild_args), 1)
                err_report = json.loads((root / "out2/test-index.json").read_text(encoding="utf-8"))
                self.assertIn("Cached test binary is stale or changed", err_report["error"])

                # Subsequent normal build publishes updated stamp that --no-build accepts.
                rebuild_args = Namespace(out=root / "out3", package="render", target="lib", filters=["icon_test"],
                                         suite=None, no_build=False, reuse_passed=False, list=False,
                                         build_timeout=5, timeout=5)
                self.assertEqual(fast.execute(rebuild_args), 0)
                nobuild_ok = Namespace(out=root / "out4", package="render", target="lib", filters=["icon_test"],
                                       suite=None, no_build=True, reuse_passed=False, list=False,
                                       build_timeout=5, timeout=5)
                self.assertEqual(fast.execute(nobuild_ok), 0)

    def test_reuse_requires_exact_binary_environment_runner_and_execution_log(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "proof.json"
            log = path.with_suffix(".log")
            log.write_text("test a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored;")
            proof = dict(binary_sha256="bin", environment={}, runner_sha256=fast.digest(fast.__file__),
                         selected=["a", "b"], log_sha256=fast.digest(log))
            path.write_text(json.dumps(proof))
            self.assertIsNotNone(fast.reusable_proof(path, "bin", {}, ["a"]))
            for binary, env, names in [("new", {}, ["a"]), ("bin", {"RUSTFLAGS": "new"}, ["a"]), ("bin", {}, ["c"])]:
                self.assertIsNone(fast.reusable_proof(path, binary, env, names))
            proof["runner_sha256"] = "old"
            path.write_text(json.dumps(proof))
            self.assertIsNone(fast.reusable_proof(path, "bin", {}, ["a"]))
            proof["runner_sha256"] = fast.digest(fast.__file__)
            path.write_text(json.dumps(proof))
            log.write_text("test result: ok. 1 passed; 0 failed; 1 ignored;")
            self.assertIsNone(fast.reusable_proof(path, "bin", {}, ["a"]))
            proof["log_sha256"] = fast.digest(log)
            path.write_text(json.dumps(proof))
            self.assertIsNone(fast.reusable_proof(path, "bin", {}, ["a"]))
    def test_real_inventory_excludes_benchmarks_and_summary(self):
        self.assertEqual(fast.inventory("a::b: test\nc: benchmark\n1 test, 1 benchmark"), ["a::b"])

    def test_every_filter_must_match_even_if_another_matches(self):
        with self.assertRaisesRegex(ValueError, "zero tests"):
            fast.select_tests(["gait::a"], ["gait", "typo"])
        self.assertEqual(fast.select_tests(["gait::a", "gait::b"], ["gait", "::a"]), ["gait::a", "gait::b"])

    def test_skip_is_explicit_and_rejects_unknown_or_empty_selection(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "fixture.exe"
            binary.write_bytes(b"original")
            args = Namespace(out=root / "result", package="fx", target="lib", filters=["a"],
                             skip=["heavy", "heavy"], suite=None, no_build=False, reuse_passed=False,
                             list=False, build_timeout=5, timeout=5)
            commands = []

            def fake_run(command, log, timeout, env):
                commands.append(command)
                if "--no-run" in command:
                    return 0, .01, json.dumps(dict(reason="compiler-artifact", executable=str(binary), profile=dict(test=True)))
                if "--list" in command:
                    return 0, .01, "a::heavy: test\na::small: test\n"
                if "a::heavy" in command:
                    return 0, .01, "test a::heavy ... ok\ntest a::small ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored;"
                return 0, .01, "test a::small ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;"

            with mock.patch.object(fast, "ROOT", root), mock.patch.object(fast, "source_hash", return_value="stable"), \
                    mock.patch.object(fast, "background_environment", return_value={}), \
                    mock.patch.object(fast, "run", side_effect=fake_run):
                self.assertEqual(fast.execute(args), 0)
                report = json.loads((args.out / "test-index.json").read_text())
                result = report["results"][0]
                self.assertEqual(report["skip_filters"], ["heavy"])
                self.assertEqual(result["selected"], ["a::small"])
                self.assertEqual(result["skipped"], ["a::heavy"])
                self.assertEqual(result["selected_count"], 1)
                self.assertNotIn("a::heavy", commands[-1])
                args.skip = ["absent"]
                args.out = root / "unknown"
                self.assertEqual(fast.execute(args), 1)
                report = json.loads((args.out / "test-index.json").read_text())
                self.assertFalse(report["success"])
                self.assertIn("Skip filters matched zero", report["error"])
                self.assertEqual(report["skip_filters"], ["absent"])
                args.skip = ["a::"]
                args.out = root / "all-skipped"
                before = len(commands)
                self.assertEqual(fast.execute(args), 1)
                report = json.loads((args.out / "test-index.json").read_text())
                self.assertFalse(report["success"])
                self.assertIn("No tests remain", report["error"])
                self.assertEqual(report["results"][0]["skipped"], ["a::heavy", "a::small"])
                self.assertEqual(report["results"][0]["selected"], [])
                self.assertEqual(len(commands) - before, 2)  # Build and inventory only.
                for empty in [[""], ["   "]]:
                    args.skip = empty
                    args.out = root / f"empty-{len(empty[0])}"
                    before = len(commands)
                    self.assertEqual(fast.execute(args), 1)
                    report = json.loads((args.out / "test-index.json").read_text())
                    self.assertFalse(report["success"])
                    self.assertIn("Empty --skip", report["error"])
                    self.assertEqual(len(commands), before)  # Rejected before build or inventory.
                with mock.patch.object(fast.sys, "argv", ["test-fast.py", "--suite", "fx", "--skip", ""]), \
                        mock.patch.object(fast.sys, "stderr", __import__("io").StringIO()):
                    with self.assertRaises(SystemExit) as exit_ctx:
                        fast.main()
                    self.assertEqual(exit_ctx.exception.code, 2)

    def test_should_panic_suffix_matches_inventory_without_hiding_failure(self):
        passing = "test math::overflow - should panic ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;"
        self.assertEqual(fast.completed_tests(passing, ["math::overflow"])["passed"], 1)
        failing = "test math::overflow - should panic ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;"
        self.assertEqual(fast.completed_tests(failing, ["math::overflow"])["failed"], 1)
        with self.assertRaises(ValueError):
            fast.completed_tests(passing.replace(" - should panic", " - nearly should panic"), ["math::overflow"])

    def test_zero_or_ignored_only_is_not_a_pass(self):
        for text, expected in [("test result: ok. 0 passed; 0 failed; 0 ignored;", 1),
                               ("test result: ok. 0 passed; 0 failed; 1 ignored;", 1)]:
            with self.assertRaises(ValueError):
                fast.completed_counts(text, expected)

    def test_failures_and_partial_execution_are_visible(self):
        text = "test result: FAILED. 2 passed; 1 failed; 0 ignored;"
        self.assertEqual(fast.completed_counts(text, 3)["failed"], 1)
        with self.assertRaises(ValueError):
            fast.completed_counts(text, 4)

    def test_stale_sources_environment_and_changed_binary_are_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder) / "test.exe"
            binary.write_bytes(b"binary")
            stamp = dict(binary=str(binary), binary_sha256=fast.digest(binary), source_sha256="old", build_environment={})
            fast.verify_cached(stamp, "old", {})
            for fingerprint, env in [("new", {}), ("old", {"RUSTFLAGS": "changed"})]:
                with self.assertRaises(ValueError):
                    fast.verify_cached(stamp, fingerprint, env)
            binary.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                fast.verify_cached(stamp, "old", {})

    def test_windows_shell_uses_available_powershell(self):
        with mock.patch.object(fast.shutil, "which", side_effect=["C:/pwsh", "C:/powershell"]):
            self.assertEqual(fast.windows_shell(), "C:/pwsh")
        with mock.patch.object(fast.shutil, "which", side_effect=[None, "C:/powershell"]):
            self.assertEqual(fast.windows_shell(), "C:/powershell")
        with mock.patch.object(fast.shutil, "which", return_value=None):
            with self.assertRaisesRegex(RuntimeError, "PowerShell"):
                fast.windows_shell()

    def test_cargo_local_uses_scoped_execution_policy(self):
        with mock.patch.object(fast, "windows_shell", return_value="powershell"):
            command = fast.cargo_local_command()
        self.assertEqual(command[:4], ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass"])
        self.assertEqual(command[4], "-File")
        self.assertTrue(command[5].endswith("cargo-local.ps1"))


class TimeoutCleanupTests(unittest.TestCase):
    def check_windows_timeout(self, tree_failure, child_still_running=False):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "timeout.log"
            child = mock.Mock(pid=12345)
            child.poll.return_value = None
            child.wait.side_effect = [subprocess.TimeoutExpired(["owned"], 1),
                                     subprocess.TimeoutExpired(["owned"], 10) if child_still_running else 0]
            with mock.patch.object(fast.os, "name", "nt"), \
                    mock.patch.object(fast.subprocess, "CREATE_NO_WINDOW", 0, create=True), \
                    mock.patch.object(fast.subprocess, "Popen", return_value=child), \
                    mock.patch.object(fast.subprocess, "run", side_effect=tree_failure) as stop:
                message = "child cleanup did not finish" if child_still_running else "Timed out after 1s"
                with self.assertRaisesRegex(RuntimeError, message):
                    fast.run(["owned"], log, 1, {})
            self.assertEqual(stop.call_args.args[0], ["taskkill", "/PID", "12345", "/T", "/F"])
            self.assertEqual(stop.call_args.kwargs["timeout"], 10)
            child.kill.assert_called_once_with()
            self.assertEqual(child.wait.call_args_list, [mock.call(timeout=1), mock.call(timeout=10)])

    def test_failed_tree_cleanup_uses_owned_handle_and_bounded_join(self):
        self.check_windows_timeout(lambda *a, **k: subprocess.CompletedProcess(a[0], 1))

    def test_hung_tree_cleanup_still_terminates_the_owned_child(self):
        self.check_windows_timeout(lambda *a, **k: (_ for _ in ()).throw(subprocess.TimeoutExpired(a[0], 10)))

    def test_failed_direct_join_reports_incomplete_cleanup(self):
        self.check_windows_timeout(lambda *a, **k: subprocess.CompletedProcess(a[0], 1), True)


if __name__ == "__main__":
    unittest.main()
