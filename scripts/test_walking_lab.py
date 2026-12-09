"""Unit tests for scripts/walking-lab.py (zero GPU, zero live Cargo/SIM runs)."""
from contextlib import nullcontext
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location("walking_lab", Path(__file__).with_name("walking-lab.py"))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def make_run_record(
    surface="ConcreteSteelStairs",
    surface_slug="stairs",
    walker="Strider",
    walker_slug="strider",
    **overrides,
):
    rec = {
        "surface": surface,
        "surface_slug": surface_slug,
        "walker": walker,
        "walker_slug": walker_slug,
        "ticks_simulated": 420,
        "reached": True,
        "arrival_tick": 210,
        "start_delay": 1,
        "stall_ticks": 0,
        "stall_causes": {},
        "recovery_escapes": 0,
        "replans": 0,
        "mean_spd_pct": 88.5,
        "min_transit_spd_pct": 64.0,
        "path_eff_pct": 94.2,
        "window_rejections": 0,
        "step_p50_us": 85,
        "step_p95_us": 130,
        "step_p99_us": 165,
        "motor_p99_us": 92,
        "max_tick_us": 210,
        "max_pelvis_dy_u": 0.14,
        "mean_pelvis_jerk": 0.012,
        "max_tilt_step_deg": 2.4,
        "max_floor_jump_u": 0.10,
        "min_com_margin_mm": 185.0,
        "duty_actual_pct": 68.0,
        "zero_planted_ticks": 0,
        "zero_ready_ticks": 0,
        "riser_wait_ticks": 0,
        "max_touchdown_err_u": 0.04,
        "max_planted_slide_mm": 1.2,
        "max_ext_pct": 84.0,
        "max_knee_delta_deg": 12.5,
        "max_knee_at_90pct_deg": 28.0,
        "max_contact_error_mm": 6.0,
        "lin_hull_vel_kink_u_s": 0.42,
        "hermite_hull_vel_kink_u_s": 0.0,
        "mid_tick_chord_mm": 4.5,
        "lerp_200fps_knee_dps": 410.0,
        "hermite_200fps_knee_dps": 145.0,
        "state_hash": "0x0123456789abcdef",
        "replay_passed": True,
        "matter_balanced": True,
        "snapshots": [],
    }
    rec.update(overrides)
    return rec


def make_summary(runs=None, **top_overrides):
    runs = runs if runs is not None else [make_run_record()]
    raw = {
        "schema_version": 1,
        "tick_rate": 20,
        "world_mm": 100,
        "jobs": 1,
        "profile_cpu": True,
        "replay_check": True,
        "overrides": {},
        "wall_ms": 42,
        "runs": runs,
    }
    raw.update(top_overrides)
    return lab.normalize_summary(raw)


def make_trace_fixture(case_key="ConcreteSteelStairs/Strider", event_reason="Touchdown"):
    frames = []
    for tick in range(6):
        rx = 1000.0 + tick * 80.0
        planted0 = 1 if tick != 2 else 0
        ready0 = 1 if tick not in (2, 3) else 0
        frames.append({
            "tick": tick,
            "root_mm": [rx, 520.0 + tick * 5.0, 1000.0],
            "hull_y_mm": 520.0 + tick * 5.0,
            "head_rad": 0.1 * tick,
            "up": [0.0, 1.0, 0.0],
            "tilt_deg": 1.5 * (tick % 3),
            "speed_pct": 92.0,
            "com_margin_mm": 140.0 if tick != 4 else -12.0,
            "support_poly_xz_mm": [
                [rx - 300.0, 700.0],
                [rx + 300.0, 700.0],
                [rx + 300.0, 1300.0],
                [rx - 300.0, 1300.0],
            ],
            "cpu_us": {"total": 90, "route": 10, "motor": 42, "feet": 23, "world": 15},
            "events": [{"leg": 0, "reason": event_reason}] if tick == 3 else [],
            "legs": [
                {
                    "leg": 0,
                    "planted": planted0,
                    "ready": ready0,
                    "severed": 0,
                    "swing_progress": 0.5 if not planted0 else 0.0,
                    "ext_pct": 96.5 if tick == 2 else 78.0,
                    "knee_deg": 58.0,
                    "contact_err_mm": 2.0,
                    "hip_mm": [rx + 180.0, 480.0, 1220.0],
                    "knee_mm": [rx + 260.0, 310.0, 1310.0],
                    "ankle_mm": [rx + 290.0, 40.0 if not planted0 else 0.0, 1340.0],
                    "sole_up": [0.0, 1.0, 0.0],
                },
                {
                    "leg": 1,
                    "planted": 1,
                    "ready": 1,
                    "severed": 1 if tick == 5 else 0,
                    "swing_progress": 0.0,
                    "ext_pct": 74.0,
                    "knee_deg": 62.0,
                    "contact_err_mm": 1.0,
                    "hip_mm": [rx - 180.0, 480.0, 780.0],
                    "knee_mm": [rx - 250.0, 300.0, 700.0],
                    "ankle_mm": [rx - 280.0, 0.0, 660.0],
                    "sole_up": [0.0, 1.0, 0.0],
                },
            ],
        })
    return {
        "schema_version": 1,
        "tick_rate": 20,
        "world_mm": 100,
        "cases": [
            {
                "key": case_key,
                "surface": "ConcreteSteelStairs",
                "walker": "Strider",
                "leg_count": 2,
                "legs_meta": [
                    {"leg": 0, "l1_mm": 320.0, "l2_mm": 360.0, "hip_local_mm": [180.0, -40.0, 220.0]},
                    {"leg": 1, "l1_mm": 320.0, "l2_mm": 360.0, "hip_local_mm": [-180.0, -40.0, -220.0]},
                ],
                "goal_mm": [6000.0, 1000.0],
                "frames": frames,
            }
        ],
    }


class CliValidationTests(unittest.TestCase):
    def assert_cli_rejected_before_run(self, argv):
        with mock.patch.object(lab.fast, "run") as run_mock, \
                mock.patch.object(lab.fast, "validation_slot") as slot_mock, \
                mock.patch("sys.stderr", new=io.StringIO()):
            with self.assertRaises(SystemExit) as ctx:
                lab.main(argv)
            self.assertEqual(ctx.exception.code, 2)
            run_mock.assert_not_called()
            slot_mock.assert_not_called()

    def test_invalid_cli_arguments_are_rejected_before_simulation(self):
        for bad_argv in [
            ["--walkers", "hovertank"],
            ["--surfaces", "lava_moon"],
            ["--scenario", "orbit"],
            ["--jobs", "0"],
            ["--jobs", "9"],
            ["--ticks", "0"],
            ["--fault-tick", "-1"],
            ["--sever-legs", "0,99"],
            ["--shove", "only_one"],
            ["--stall-tol", "-1"],
            ["--binary", "a.exe", "--no-build"],
            ["--sweep", "walking-terrain:multiped.typo_pct=90,100"],
            ["--sweep", "sim:a.b.c.d=10"],
            ["--sweep", "sim:walking.clearance_cm=140", "--sweep", "sim:walking.clearance_cm=160"],
            ["--sweep", "walking-terrain:multiped.step_pct=95", "--sweep", "sim:walking.clearance_cm=140", "--write-best", "single.ron"],
            ["--write-best", "out.ron"],
            ["--sweep", "sim:walking.clearance_cm=140", "--eval-candidates", "walking-ml:missing_dir"],
            ["--eval-candidates", "walking-ml:definitely_nonexistent_dir_xyz"],
            ["--compare-trace", "definitely_nonexistent_trace_xyz.json"],
        ]:
            self.assert_cli_rejected_before_run(bad_argv)

    def test_forwarded_flags_match_walking_lab_binary_contract(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "walking_lab.exe"
            binary.write_bytes(b"bin-v2")
            wt_ron = root / "wt.ron"
            sim_ron = root / "sim.ron"
            spider_ron = root / "spider.ron"
            rig_ron = root / "rig.ron"
            for p in (wt_ron, sim_ron, spider_ron, rig_ron):
                p.write_text("(ok: 1)", encoding="utf-8")
            seen_cmds = []

            def fake_run(cmd, log, timeout, env):
                seen_cmds.append(cmd)
                json_out = Path(cmd[cmd.index("--json-out") + 1])
                json_out.write_text(json.dumps(make_summary()), encoding="utf-8")
                return 0, 0.02, ""

            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run):
                rc = lab.main([
                    "--binary", str(binary),
                    "--out", str(root / "out"),
                    "--walkers", "strider,spider",
                    "--surfaces", "stairs,MoltenScorched",
                    "--scenario", "crossing",
                    "--ticks", "300",
                    "--jobs", "2",
                    "--profile-cpu",
                    "--replay-check",
                    "--walking-terrain", str(wt_ron),
                    "--sim", str(sim_ron),
                    "--spider", str(spider_ron),
                    "--walker-rig", str(rig_ron),
                    "--sever-legs", "0,2",
                    "--shove", "120,-80",
                    "--fault-tick", "90",
                    "--quiet",
                ])
            self.assertEqual(rc, 0)
            self.assertEqual(len(seen_cmds), 1)
            cmd = seen_cmds[0]
            for expected_pair in [
                ("--walkers", "strider,spider"),
                ("--surfaces", "stairs,MoltenScorched"),
                ("--scenario", "crossing"),
                ("--ticks", "300"),
                ("--jobs", "2"),
                ("--sever-legs", "0,2"),
                ("--shove", "120,-80"),
                ("--fault-tick", "90"),
                ("--walking-terrain", str(wt_ron.resolve())),
                ("--sim", str(sim_ron.resolve())),
                ("--spider", str(spider_ron.resolve())),
                ("--walker-rig", str(rig_ron.resolve())),
            ]:
                idx = cmd.index(expected_pair[0])
                self.assertEqual(cmd[idx + 1], expected_pair[1])
            self.assertIn("--profile-cpu", cmd)
            self.assertIn("--replay-check", cmd)
            self.assertIn("--quiet", cmd)


class RonSweepMutationTests(unittest.TestCase):
    def test_scoped_and_unscoped_ron_mutations_preserve_other_sections_and_comments(self):
        wt_text = (lab.fast.ROOT / "data/walking-terrain.ron").read_text(encoding="utf-8")
        mut_scoped = lab.mutate_ron_text(wt_text, "walking-terrain", "multiped.step_pct", "90")
        self.assertIn("multiped: (step_pct: 90,", mut_scoped)
        self.assertIn("biped: (step_pct: 100,", mut_scoped)
        self.assertIn("spider: (step_pct: 175,", mut_scoped)
        self.assertIn("// Course step height remains the baseline", mut_scoped)

        mut_all = lab.mutate_ron_text(wt_text, "walking-terrain", "step_pct", "110")
        self.assertIn("biped: (step_pct: 110,", mut_all)
        self.assertIn("multiped: (step_pct: 110,", mut_all)
        self.assertIn("spider: (step_pct: 110,", mut_all)

        nav_text = (lab.fast.ROOT / "data/range-navigation.ron").read_text(encoding="utf-8")
        mut_nav = lab.mutate_ron_text(nav_text, "navigation", "recovery_ticks", "16")
        # Must NOT corrupt the comment "// After recovery_ticks of obstruction"
        self.assertIn("// After recovery_ticks of obstruction", mut_nav)
        self.assertIn("recovery_ticks: 16,", mut_nav)

        ml_text = (lab.fast.ROOT / "data/walking-ml.ron").read_text(encoding="utf-8")
        mut_ml = lab.mutate_ron_text(ml_text, "walking-ml", "enabled", "false")
        self.assertIn("enabled: false,", mut_ml)
        mut_mode = lab.mutate_ron_text(ml_text, "walking-ml", "mode", "Ml")
        self.assertIn("mode: Ml,", mut_mode)
        spec_modes = lab.parse_sweep_spec("walking-ml:mode=Classical,Hybrid,Ml")
        self.assertEqual(spec_modes["values"], ["Classical", "Hybrid", "Ml"])

    def test_three_level_some_ron_mutations_across_sim_spider_and_walker_rig(self):
        rig_text = (lab.fast.ROOT / "data/walker-rig.ron").read_text(encoding="utf-8")
        mut_rig = lab.mutate_ron_text(rig_text, "walker-rig", "stride_cm", "680")
        self.assertIn("stride_cm: 680,", mut_rig)
        self.assertIn("// Heavy biped: slow, long steps", mut_rig)

        spider_text = (lab.fast.ROOT / "data/spider.ron").read_text(encoding="utf-8")
        mut_sp_speed = lab.mutate_ron_text(spider_text, "spider", "speed", "28")
        self.assertIn("speed: 28, step: 28,", mut_sp_speed)
        mut_sp_stiff = lab.mutate_ron_text(spider_text, "spider", "chassis.stiffness", "32")
        self.assertIn("stiffness: 32, damping: 8,", mut_sp_stiff)
        mut_sp_duty = lab.mutate_ron_text(spider_text, "spider", "chassis.gait.duty_pct", "70")
        self.assertIn("gait: Some((body_sway_pct: 15, lane_duty_pct: 50, stride_cm: 440, duty_pct: 70, lift_cm: 100,", mut_sp_duty)
        self.assertIn("offset_pct: (0, 50, 25, 75))),", mut_sp_duty)

        sim_text = (lab.fast.ROOT / "data/sim.ron").read_text(encoding="utf-8")
        mut_sim_clr = lab.mutate_ron_text(sim_text, "sim", "walking.clearance_cm", "165")
        self.assertIn("clearance_cm: 165,", mut_sim_clr)
        # Tracked clearance_cm must remain untouched at 45!
        self.assertIn("clearance_cm: 45,", mut_sim_clr)
        mut_sim_stride = lab.mutate_ron_text(sim_text, "sim", "walking.gait.stride_cm", "180")
        mut_sim_both = lab.mutate_ron_text(mut_sim_stride, "sim", "walking.gait.lift_cm", "48")
        self.assertIn("stride_cm: 180,", mut_sim_both)
        self.assertIn("lift_cm: 48,", mut_sim_both)
        # Cyrillic comments in sim.ron must remain intact!
        self.assertIn("// Числа тика.", mut_sim_both)
        self.assertIn("// Legs cancel most drive torque", mut_sim_both)

    def test_unknown_fields_sections_and_type_mismatches_are_rejected(self):
        wt_text = (lab.fast.ROOT / "data/walking-terrain.ron").read_text(encoding="utf-8")
        nav_text = (lab.fast.ROOT / "data/range-navigation.ron").read_text(encoding="utf-8")
        ml_text = (lab.fast.ROOT / "data/walking-ml.ron").read_text(encoding="utf-8")
        sim_text = (lab.fast.ROOT / "data/sim.ron").read_text(encoding="utf-8")
        spider_text = (lab.fast.ROOT / "data/spider.ron").read_text(encoding="utf-8")
        rig_text = (lab.fast.ROOT / "data/walker-rig.ron").read_text(encoding="utf-8")

        for text, target, field, val in [
            (wt_text, "walking-terrain", "multiped.typo_pct", "90"),
            (wt_text, "walking-terrain", "hovercraft.step_pct", "90"),
            (wt_text, "walking-terrain", "biped.min_support_pct", "50"),  # absent in biped
            (wt_text, "walking-terrain", "nonexistent_field", "10"),
            (wt_text, "walking-terrain", "multiped.step_pct", "true"),
            (wt_text, "walking-terrain", "multiped.step_pct", "90.5"),
            (wt_text, "walking-terrain", "spider.real_foot_supports", "1"),
            (nav_text, "navigation", "unknown_top_field", "42"),
            (ml_text, "walking-ml", "leg_l1", "0"),
            (sim_text, "sim", "tracked.gait.duty_pct", "60"),  # gait: None in tracked!
            (sim_text, "sim", "walking.gait.offset_pct", "50"),  # tuple, non-scalar
            (sim_text, "sim", "walking.gait.lift_cm", "40.5"),  # int vs float
            (spider_text, "spider", "chassis.gait.nonexistent", "10"),
            (rig_text, "walker-rig", "offset_pct", "25"),  # tuple, non-scalar
        ]:
            with self.assertRaises(ValueError, msg=f"Expected failure for {target}:{field}={val}"):
                lab.mutate_ron_text(text, target, field, val)

    def test_sweep_runs_all_values_with_zero_recompilation_and_writes_sweep_json(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "walking_lab.exe"
            binary.write_bytes(b"sweep-bin")
            calls = []

            def fake_run(cmd, log, timeout, env):
                calls.append(cmd)
                self.assertNotIn("cargo", cmd[0].lower())
                batch_in = Path(cmd[cmd.index("--batch") + 1])
                batch_out = Path(cmd[cmd.index("--batch-out") + 1])
                payload = json.loads(batch_in.read_text(encoding="utf-8"))
                out_pts = []
                for pt in payload["points"]:
                    wt_override = Path(pt["walking_terrain"])
                    self.assertTrue(wt_override.is_file())
                    content = wt_override.read_text(encoding="utf-8")
                    m = __import__("re").search(r"multiped:\s*\(step_pct:\s*(\d+)", content)
                    step_val = int(m.group(1))
                    summary = make_summary([make_run_record(mean_spd_pct=float(step_val) * 0.8)])
                    out_pts.append({"id": pt["id"], "label": pt["label"], "summary": summary})
                batch_out.write_text(
                    json.dumps({"schema_version": 1, "wall_ms": 12.5, "points": out_pts}),
                    encoding="utf-8",
                )
                return 0, 0.02, ""

            out_dir = root / "out"
            best_ron = root / "winner.ron"
            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run):
                rc = lab.main([
                    "--binary", str(binary),
                    "--out", str(out_dir),
                    "--sweep", "walking-terrain:multiped.step_pct=90,100,110",
                    "--write-best", str(best_ron),
                    "--quiet",
                ])
            self.assertEqual(rc, 0)
            # Single-process --batch execution!
            self.assertEqual(len(calls), 1)
            sweep_report = json.loads((out_dir / "sweep.json").read_text(encoding="utf-8"))
            self.assertTrue(sweep_report["batch_mode"])
            self.assertFalse(sweep_report["recompiled"])
            self.assertEqual([p["value"] for p in sweep_report["points"]], ["90", "100", "110"])
            self.assertEqual([p["mean_spd_pct"] for p in sweep_report["points"]], [72.0, 80.0, 88.0])
            self.assertEqual(len({p["ron_sha256"] for p in sweep_report["points"]}), 3)
            self.assertEqual(sweep_report["best_point_id"], "2")
            self.assertIn("110", sweep_report["best_label"])
            self.assertTrue(best_ron.is_file())
            self.assertIn("multiped: (step_pct: 110,", best_ron.read_text(encoding="utf-8"))

    def test_sweep_falls_back_to_sequential_when_batch_not_supported(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "legacy_walking_lab.exe"
            binary.write_bytes(b"legacy-bin")
            seq_calls = 0

            def fake_run(cmd, log, timeout, env):
                nonlocal seq_calls
                if "--batch" in cmd:
                    return 2, 0.005, "unknown flag --batch"
                seq_calls += 1
                wt_override = Path(cmd[cmd.index("--walking-terrain") + 1])
                m = __import__("re").search(r"multiped:\s*\(step_pct:\s*(\d+)", wt_override.read_text(encoding="utf-8"))
                step_val = int(m.group(1))
                json_out = Path(cmd[cmd.index("--json-out") + 1])
                json_out.write_text(json.dumps(make_summary([make_run_record(mean_spd_pct=float(step_val))])), encoding="utf-8")
                return 0, 0.01, ""

            out_dir = root / "out_seq"
            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run):
                rc = lab.main([
                    "--binary", str(binary),
                    "--out", str(out_dir),
                    "--sweep", "walking-terrain:multiped.step_pct=95,105",
                    "--quiet",
                ])
            self.assertEqual(rc, 0)
            self.assertEqual(seq_calls, 2)
            report = json.loads((out_dir / "sweep.json").read_text(encoding="utf-8"))
            self.assertFalse(report["batch_mode"])
            self.assertEqual(report["best_point_id"], "1")

    def test_2d_cartesian_grid_sweep_pareto_ranker_and_write_best_dir(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "walking_lab.exe"
            binary.write_bytes(b"grid-bin")

            def fake_run(cmd, log, timeout, env):
                batch_in = Path(cmd[cmd.index("--batch") + 1])
                batch_out = Path(cmd[cmd.index("--batch-out") + 1])
                payload = json.loads(batch_in.read_text(encoding="utf-8"))
                self.assertEqual(len(payload["points"]), 4)
                out_pts = []
                for pt in payload["points"]:
                    # Verify exact 8-key flat batch.json contract
                    self.assertEqual(
                        set(pt.keys()),
                        {"id", "label", "walking_terrain", "walking_ml", "navigation", "sim", "spider", "walker_rig"},
                    )
                    wt_txt = Path(pt["walking_terrain"]).read_text(encoding="utf-8")
                    sim_txt = Path(pt["sim"]).read_text(encoding="utf-8")
                    step_v = int(__import__("re").search(r"multiped:\s*\(step_pct:\s*(\d+)", wt_txt).group(1))
                    lift_v = int(__import__("re").search(r"lift_cm:\s*(\d+)", sim_txt).group(1))
                    # Make (110, 45) fast but INFEASIBLE (stalled), so feasible (110, 35) MUST win Pareto rank #1!
                    if step_v == 110 and lift_v == 45:
                        rec = make_run_record(mean_spd_pct=99.0, stall_ticks=4)
                    else:
                        rec = make_run_record(mean_spd_pct=float(step_v) * 0.5 + float(lift_v) * 0.4, stall_ticks=0)
                    out_pts.append({"id": pt["id"], "label": pt["label"], "summary": make_summary([rec])})
                batch_out.write_text(
                    json.dumps({"schema_version": 1, "wall_ms": 25.0, "points": out_pts}),
                    encoding="utf-8",
                )
                return 0, 0.03, ""

            out_dir = root / "grid_out"
            best_dir = root / "best_rons"
            stdout_buf = io.StringIO()
            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run), \
                    mock.patch("sys.stdout", new=stdout_buf):
                rc = lab.main([
                    "--binary", str(binary),
                    "--out", str(out_dir),
                    "--sweep", "walking-terrain:multiped.step_pct=95,110",
                    "--sweep", "sim:walking.gait.lift_cm=35,45",
                    "--write-best", str(best_dir),
                ])
            self.assertEqual(rc, 0)
            self.assertIn("★ BEST", stdout_buf.getvalue())
            report = json.loads((out_dir / "sweep.json").read_text(encoding="utf-8"))
            self.assertEqual(len(report["points"]), 4)
            # Point 2 is (step_pct=110, lift_cm=35) -> feasible, beats infeasible Point 3 (110, 45) which gets -10000 penalty
            self.assertEqual(report["best_point_id"], "2")
            self.assertTrue(report["points"][2]["is_best"])
            self.assertFalse(report["points"][3]["feasible"])
            self.assertLess(report["points"][3]["quality_score"], -9000.0)
            # --write-best <dir> writes both mutated targets under stock filenames!
            self.assertTrue((best_dir / "walking-terrain.ron").is_file())
            self.assertTrue((best_dir / "sim.ron").is_file())
            self.assertIn("multiped: (step_pct: 110,", (best_dir / "walking-terrain.ron").read_text(encoding="utf-8"))
            self.assertIn("lift_cm: 35,", (best_dir / "sim.ron").read_text(encoding="utf-8"))

    def test_eval_candidates_directory_and_comma_list_and_write_best(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "walking_lab.exe"
            binary.write_bytes(b"eval-bin")
            cand_dir = root / "ml_ckpts"
            cand_dir.mkdir()
            c1 = cand_dir / "ckpt_a.ron"
            c2 = cand_dir / "ckpt_b.ron"
            c1.write_text("(enabled: true, motor_weight_milli: 200)", encoding="utf-8")
            c2.write_text("(enabled: true, motor_weight_milli: 450)", encoding="utf-8")

            def fake_run(cmd, log, timeout, env):
                batch_in = Path(cmd[cmd.index("--batch") + 1])
                batch_out = Path(cmd[cmd.index("--batch-out") + 1])
                payload = json.loads(batch_in.read_text(encoding="utf-8"))
                out_pts = []
                for pt in payload["points"]:
                    ml_txt = Path(pt["walking_ml"]).read_text(encoding="utf-8")
                    spd = 91.0 if "450" in ml_txt else 76.0
                    out_pts.append({"id": pt["id"], "label": pt["label"], "summary": make_summary([make_run_record(mean_spd_pct=spd)])})
                batch_out.write_text(json.dumps({"schema_version": 1, "wall_ms": 9.0, "points": out_pts}), encoding="utf-8")
                return 0, 0.01, ""

            winner_ron = root / "best_ml.ron"
            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run):
                rc = lab.main([
                    "--binary", str(binary),
                    "--out", str(root / "eval_out"),
                    "--eval-candidates", f"walking-ml:{cand_dir}",
                    "--write-best", str(winner_ron),
                    "--quiet",
                ])
                self.assertEqual(rc, 0)
                self.assertIn("450", winner_ron.read_text(encoding="utf-8"))
                # Also verify comma-separated candidate paths
                rc2 = lab.main([
                    "--binary", str(binary),
                    "--out", str(root / "eval_csv_out"),
                    "--eval-candidates", f"walking-ml:{c1},{c2}",
                    "--quiet",
                ])
                self.assertEqual(rc2, 0)


class BoundedAffinityAndFileCacheTests(unittest.TestCase):
    def test_even_core_affinity_mask_and_windows_topology_intersection(self):
        self.assertEqual(lab.compute_even_affinity_mask(1), 0x5)
        self.assertEqual(lab.compute_even_affinity_mask(2), 0x5)
        self.assertEqual(lab.compute_even_affinity_mask(3), 0x15)
        self.assertEqual(lab.compute_even_affinity_mask(4), 0x55)
        self.assertEqual(lab.compute_even_affinity_mask(None), 0x55)
        # Intersected with 4-logical-core VM mask (0x0f -> 0x05)
        self.assertEqual(lab.compute_even_affinity_mask(4, sys_mask=0x0F), 0x05)
        # Fallback to sys_mask when intersection with even cores is 0 (e.g. odd-only container mask 0x02)
        self.assertEqual(lab.compute_even_affinity_mask(4, sys_mask=0x02), 0x02)

        applied = {}
        fake_kernel = mock.MagicMock()
        fake_kernel.GetCurrentProcess.return_value = 1234

        def fake_get_aff(handle, proc_ptr, sys_ptr):
            sys_ptr._obj.value = 0xFF
            return 1

        fake_kernel.GetProcessAffinityMask.side_effect = fake_get_aff
        fake_kernel.SetPriorityClass.side_effect = lambda h, p: applied.setdefault("prio", p) and 1
        fake_kernel.SetProcessAffinityMask.side_effect = lambda h, m: applied.setdefault("mask", m) and 1

        with mock.patch.object(lab.os, "name", "nt"), \
                mock.patch.object(lab.ctypes, "WinDLL", return_value=fake_kernel):
            env = lab.bounded_lab_environment(jobs=4)
        self.assertEqual(env["CARGO_BUILD_JOBS"], "2")
        self.assertEqual(env["RAYON_NUM_THREADS"], "1")
        self.assertEqual(env["RUST_TEST_THREADS"], "1")
        self.assertEqual(applied["prio"], 0x4000)
        self.assertEqual(applied["mask"], 0x55)

        fake_kernel.SetProcessAffinityMask.side_effect = lambda h, m: 0
        with mock.patch.object(lab.os, "name", "nt"), \
                mock.patch.object(lab.ctypes, "WinDLL", return_value=fake_kernel):
            with self.assertRaises(RuntimeError):
                lab.bounded_lab_environment(jobs=4)

    def test_walking_lab_filecache_skips_rehash_when_mtime_and_size_match(self):
        with tempfile.TemporaryDirectory() as folder:
            fake_root = Path(folder)
            (fake_root / "Cargo.toml").write_text("[workspace]", encoding="utf-8")
            (fake_root / "crates/sim-core/src").mkdir(parents=True)
            (fake_root / "data").mkdir(parents=True)
            (fake_root / "assets").mkdir(parents=True)
            (fake_root / "assets/canon.txt").write_text("v1", encoding="utf-8")
            rs_file = fake_root / "crates/sim-core/src/lib.rs"
            rs_file.write_text('const C: &str = include_str!("../../../assets/canon.txt");', encoding="utf-8")
            ron_file = fake_root / "data/sim.ron"
            ron_file.write_text("(gravity: 98)", encoding="utf-8")

            fps1 = lab.walking_compile_fingerprints(fake_root)
            cache_file = fake_root / "target/walking-lab-filecache.json"
            self.assertTrue(cache_file.is_file())
            cache_data = json.loads(cache_file.read_text(encoding="utf-8"))
            self.assertIn("crates/sim-core/src/lib.rs", cache_data)
            self.assertEqual(len(cache_data["crates/sim-core/src/lib.rs"]), 4)
            self.assertEqual(cache_data["crates/sim-core/src/lib.rs"][3], ["../../../assets/canon.txt"])

            # Warm run: only walking-lab-filecache.json itself may be read; zero source/RON read_bytes calls!
            orig_read_bytes = Path.read_bytes
            source_reads = []

            def spy_read_bytes(self_path):
                if self_path.suffix in {".rs", ".ron", ".toml", ".txt"}:
                    source_reads.append(self_path)
                return orig_read_bytes(self_path)

            with mock.patch.object(Path, "read_bytes", spy_read_bytes):
                fps2 = lab.walking_compile_fingerprints(fake_root)
            self.assertEqual(source_reads, [])
            self.assertEqual(fps1, fps2)

            # Mutating RON size/content invalidates only that file and updates hash!
            ron_file.write_text("(gravity: 105)", encoding="utf-8")
            fps3 = lab.walking_compile_fingerprints(fake_root)
            self.assertNotEqual(fps3["rust_source_sha256"], fps1["rust_source_sha256"])
            self.assertEqual(fps3["crates_sha256"], fps1["crates_sha256"])

            # Corrupting walking-lab-filecache.json recovers cleanly and produces identical digests!
            cache_file.write_text("{corrupt-json", encoding="utf-8")
            fps4 = lab.walking_compile_fingerprints(fake_root)
            self.assertEqual(fps4, fps3)


class SmartBinaryCacheTests(unittest.TestCase):
    def test_smart_stamp_skips_rebuild_even_when_overridden_ron_changes(self):
        with tempfile.TemporaryDirectory() as folder:
            fake_root = Path(folder)
            for rel, content in [
                ("Cargo.toml", "[workspace]"),
                ("Cargo.lock", "version = 3"),
                ("scripts/cargo-local.ps1", "# ps1"),
                ("crates/sim-core/src/lib.rs", "pub fn ok() {}"),
                ("data/walking-terrain.ron", "(biped: (step_pct: 100))"),
                ("data/walking-ml.ron", "(enabled: true)"),
            ]:
                p = fake_root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(content, encoding="utf-8")

            built_exe = fake_root / "target/sim-test/walking_lab.exe"
            built_exe.parent.mkdir(parents=True, exist_ok=True)
            built_exe.write_bytes(b"compiled-v1")
            build_count = 0

            def fake_run(cmd, log, timeout, env):
                nonlocal build_count
                if "build" in cmd and "walking_lab" in cmd:
                    build_count += 1
                    artifact = json.dumps({
                        "reason": "compiler-artifact",
                        "executable": str(built_exe),
                        "target": {"name": "walking_lab"},
                    })
                    return 0, 0.25, artifact
                json_out = Path(cmd[cmd.index("--json-out") + 1])
                json_out.write_text(json.dumps(make_summary()), encoding="utf-8")
                return 0, 0.01, ""

            with mock.patch.object(lab.fast, "ROOT", fake_root), \
                    mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab.fast, "background_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run):
                # 1st run builds Cargo and writes target/walking-lab-stamp.json.
                self.assertEqual(lab.main(["--out", str(fake_root / "o1"), "--quiet"]), 0)
                self.assertEqual(build_count, 1)
                self.assertTrue((fake_root / "target/walking-lab-stamp.json").is_file())

                # 2nd run hits smart cache with zero Cargo invocations.
                self.assertEqual(lab.main(["--out", str(fake_root / "o2"), "--quiet"]), 0)
                self.assertEqual(build_count, 1)

                # Edit stock walking-terrain.ron, but pass runtime --walking-terrain override -> still zero rebuild!
                (fake_root / "data/walking-terrain.ron").write_text("(biped: (step_pct: 120))", encoding="utf-8")
                override_ron = fake_root / "custom.ron"
                override_ron.write_text("(biped: (step_pct: 95))", encoding="utf-8")
                self.assertEqual(
                    lab.main(["--out", str(fake_root / "o3"), "--walking-terrain", str(override_ron), "--quiet"]),
                    0,
                )
                self.assertEqual(build_count, 1)

                # Run WITHOUT --walking-terrain override after stock .ron changed -> rebuilds!
                self.assertEqual(lab.main(["--out", str(fake_root / "o4"), "--quiet"]), 0)
                self.assertEqual(build_count, 2)

                # Tamper with cached binary and pass --no-build -> rejected!
                built_exe.write_bytes(b"corrupted")
                with mock.patch("sys.stderr", new=io.StringIO()):
                    self.assertEqual(lab.main(["--no-build", "--out", str(fake_root / "o5"), "--quiet"]), 1)

    def test_no_build_uses_sim_test_binary_when_stamp_absent_and_rejects_midrun_tamper(self):
        with tempfile.TemporaryDirectory() as folder:
            fake_root = Path(folder)
            with mock.patch.object(lab.fast, "ROOT", fake_root), \
                    mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab.fast, "background_environment", return_value={}), \
                    mock.patch("sys.stderr", new=io.StringIO()):
                # Neither stamp nor binary exists -> fails cleanly
                self.assertEqual(lab.main(["--no-build", "--out", str(fake_root / "m0"), "--quiet"]), 1)

                # Binary exists without stamp -> uses target/sim-test/walking_lab.exe
                exe = fake_root / "target/sim-test/walking_lab.exe"
                exe.parent.mkdir(parents=True, exist_ok=True)
                exe.write_bytes(b"precompiled")
                tamper = False

                def fake_run(cmd, log, timeout, env):
                    if "--list" in cmd:
                        return 0, 0.01, '{"walkers":["strider"]}'
                    json_out = Path(cmd[cmd.index("--json-out") + 1])
                    json_out.write_text(json.dumps(make_summary()), encoding="utf-8")
                    if tamper:
                        exe.write_bytes(b"replaced-during-run")
                    return 0, 0.01, ""

                with mock.patch.object(lab.fast, "run", side_effect=fake_run), \
                        mock.patch("sys.stdout", new=io.StringIO()) as out_buf:
                    self.assertEqual(lab.main(["--no-build", "--list", "--out", str(fake_root / "m1")]), 0)
                    self.assertIn('"strider"', out_buf.getvalue())
                    self.assertEqual(lab.main(["--no-build", "--out", str(fake_root / "m2"), "--quiet"]), 0)
                    tamper = True
                    self.assertEqual(lab.main(["--no-build", "--out", str(fake_root / "m3"), "--quiet"]), 1)
                    manifest = json.loads((fake_root / "m3/manifest.json").read_text(encoding="utf-8"))
                    self.assertIn("Executable changed", manifest["error"])


class BaselineDiffGateAndDiagnosticsTests(unittest.TestCase):
    def test_save_diff_and_gate_exit_codes(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "walking_lab.exe"
            binary.write_bytes(b"bin")
            baseline_path = root / "baseline.json"
            current_record = make_run_record()

            def fake_run(cmd, log, timeout, env):
                json_out = Path(cmd[cmd.index("--json-out") + 1])
                json_out.write_text(json.dumps(make_summary([dict(current_record)])), encoding="utf-8")
                return 0, 0.01, ""

            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab.fast, "background_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run), \
                    mock.patch("sys.stderr", new=io.StringIO()):
                # Save baseline
                self.assertEqual(
                    lab.main(["--binary", str(binary), "--out", str(root / "base_out"),
                              "--save-baseline", str(baseline_path), "--quiet"]),
                    0,
                )
                self.assertTrue(baseline_path.is_file())

                # Identical run passes --diff-baseline --gate with exit code 0
                self.assertEqual(
                    lab.main(["--binary", str(binary), "--out", str(root / "pass_out"),
                              "--diff-baseline", str(baseline_path), "--gate", "--quiet"]),
                    0,
                )
                diff = json.loads((root / "pass_out/diff.json").read_text(encoding="utf-8"))
                self.assertTrue(diff["cases"][0]["hash_same"])
                self.assertEqual(diff["cases"][0]["Δstalls"], 0)

                # Stall increase fails --gate with exit code 2, passes with --stall-tol 3
                current_record = make_run_record(stall_ticks=2, state_hash="0xdifferent")
                self.assertEqual(
                    lab.main(["--binary", str(binary), "--out", str(root / "stall_fail"),
                              "--diff-baseline", str(baseline_path), "--gate", "--quiet"]),
                    2,
                )
                self.assertEqual(
                    lab.main(["--binary", str(binary), "--out", str(root / "stall_tol_ok"),
                              "--diff-baseline", str(baseline_path), "--gate", "--stall-tol", "3", "--quiet"]),
                    0,
                )

                # Reached drop, recovery escape, replay failure, matter imbalance, pelvis_dy increase all return 2
                for bad_override in [
                    dict(reached=False, arrival_tick=None),
                    dict(recovery_escapes=1),
                    dict(replay_passed=False),
                    dict(matter_balanced=False),
                    dict(max_pelvis_dy_u=0.30),
                    dict(max_tilt_step_deg=5.0),
                ]:
                    current_record = make_run_record(**bad_override)
                    rc = lab.main([
                        "--binary", str(binary),
                        "--out", str(root / "reg_out"),
                        "--diff-baseline", str(baseline_path),
                        "--gate",
                        "--quiet",
                    ])
                    self.assertEqual(rc, 2, f"Expected exit code 2 for {bad_override}")

                # Standalone --gate (without --diff-baseline) passes when clean and returns 2 on unreached
                current_record = make_run_record()
                self.assertEqual(
                    lab.main(["--binary", str(binary), "--out", str(root / "solo_ok"), "--gate", "--quiet"]),
                    0,
                )
                current_record = make_run_record(reached=False, arrival_tick=None)
                self.assertEqual(
                    lab.main(["--binary", str(binary), "--out", str(root / "solo_fail"), "--gate", "--quiet"]),
                    2,
                )

    def test_seven_component_problem_attribution_maps_to_exact_modules(self):
        anomalous = make_summary([make_run_record(
            reached=False,
            stall_ticks=5,
            stall_causes={"TurnAlign": 5},
            min_com_margin_mm=-15.0,
            riser_wait_ticks=4,
            max_ext_pct=99.2,
            motor_p99_us=720,
            hermite_200fps_knee_dps=900.0,
            replay_passed=False,
        )])
        findings = lab.diagnose_summary(anomalous)
        modules = {f["module"] for f in findings}
        self.assertTrue(any("nav/src/vehicle/" in m for m in modules))
        self.assertTrue(any("range_steering.rs" in m for m in modules))
        self.assertTrue(any("range_motion.rs" in m for m in modules))
        self.assertTrue(any("gait.rs" in m for m in modules))
        self.assertTrue(any("render/src/gait.rs" in m for m in modules))

    def test_v2_scenario_and_foot_gap_diagnostics_and_report_columns(self):
        summary = make_summary([
            make_run_record(
                walker="Strider@A",
                walker_slug="strider@a",
                scenario="crossing",
                hull_contacts=75,
                min_foot_gap_mm=-24.5,
            ),
            make_run_record(
                surface="TerracedHills",
                surface_slug="hills",
                walker="Commander",
                walker_slug="commander",
                scenario="retarget",
                retarget_orders=4,
                min_retarget_spd_pct=14.0,
                min_foot_gap_mm=2.5,
            ),
        ])
        findings = lab.diagnose_summary(summary)
        by_metric = {f["metric"]: f for f in findings}
        self.assertEqual(by_metric["min_foot_gap_mm"]["component"], "5-FootAnchor")
        self.assertEqual(by_metric["hull_contacts"]["component"], "2-Steering")
        self.assertEqual(by_metric["min_retarget_spd_pct"]["component"], "1-Route")

        report = lab.format_summary_report(summary, findings)
        self.assertIn("FootGap", report)
        self.assertIn("HullCnt", report)
        self.assertIn("Retarg", report)
        self.assertIn("RetSpd%", report)
        self.assertIn("min_foot_gap=-24.5mm", report)
        self.assertIn("hull_contacts=75", report)
        self.assertIn("retarget_orders=4", report)
        self.assertIn("min_retarget_spd=14.0%", report)


class InspectorAndPreviewTests(unittest.TestCase):
    def test_from_trace_offline_mode_escapes_xss_and_renders_2bone_joints(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            malicious_trace = make_trace_fixture(
                case_key="</script><script>alert(1)</script>",
                event_reason="<img src=x onerror=alert(1)>",
            )
            trace_path = root / "trace.json"
            trace_path.write_text(json.dumps(malicious_trace), encoding="utf-8")
            html_dir = root / "inspector"

            with mock.patch.object(lab.fast, "run") as run_mock, \
                    mock.patch.object(lab.fast, "validation_slot") as slot_mock:
                rc = lab.main(["--from-trace", str(trace_path), "--html", str(html_dir), "--quiet"])

            self.assertEqual(rc, 0)
            run_mock.assert_not_called()
            slot_mock.assert_not_called()

            html_text = (html_dir / "index.html").read_text(encoding="utf-8")
            svg_text = (html_dir / "biomechanics.svg").read_text(encoding="utf-8")

            # XSS safety & offline invariants
            self.assertNotIn("</script><script>", html_text)
            self.assertNotIn("<img src=x", html_text)
            self.assertIn("\\u003c/script>", html_text)
            self.assertNotIn("http://", html_text)
            self.assertNotIn("https://", html_text)
            self.assertIn("#0b131a", html_text)
            self.assertIn('id="alphaSlider"', html_text)
            self.assertIn("fritschCarlson", html_text)
            self.assertIn("solveTwoBoneKnee", html_text)

            # SVG 2-bone Hip->Knee->Ankle polylines, support polygon, Hildebrand & escaping
            import xml.etree.ElementTree as ET
            ET.fromstring(svg_text)
            self.assertNotIn("<script>", svg_text)
            self.assertIn("&lt;/script&gt;", svg_text)
            self.assertIn("<polyline", svg_text)
            self.assertIn("<polygon", svg_text)
            self.assertIn('class="hildebrand-strip"', svg_text)

    def test_compare_trace_ghost_ab_terrain_silhouette_jump_bar_and_hotkeys(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            active_trace = make_trace_fixture()
            for idx, fr in enumerate(active_trace["cases"][0]["frames"]):
                fr["ground_y_mm"] = float(idx * 20)
                for leg in fr["legs"]:
                    leg["foot_floor_mm"] = float(idx * 20)
                    leg["foot_gap_mm"] = float(leg["ankle_mm"][1] - fr["ground_y_mm"])
            before_trace = make_trace_fixture(event_reason="</script><script>evil()</script>")

            active_path = root / "after.json"
            before_path = root / "before.json"
            active_path.write_text(json.dumps(active_trace), encoding="utf-8")
            before_path.write_text(json.dumps(before_trace), encoding="utf-8")
            html_dir = root / "ghost_inspector"

            rc = lab.main([
                "--from-trace", str(active_path),
                "--compare-trace", str(before_path),
                "--html", str(html_dir),
                "--quiet",
            ])
            self.assertEqual(rc, 0)
            html_text = (html_dir / "index.html").read_text(encoding="utf-8")
            self.assertNotIn("</script><script>", html_text)
            self.assertNotIn("http://", html_text)
            self.assertNotIn("https://", html_text)
            self.assertIn("const COMPARE_TRACE =", html_text)
            self.assertNotIn("const COMPARE_TRACE = null;", html_text)
            self.assertIn('id="ghostBtn"', html_text)
            self.assertIn("evaluateGhostPose", html_text)
            self.assertIn("drawTerrainSilhouette", html_text)
            self.assertIn("foot_gap_mm", html_text)
            for required_label in [
                "[Peak Tilt]",
                "[Min CoM]",
                "[Max ΔPelvis]",
                "[Max Knee °/s]",
                "[Peak CPU]",
                "[Next Event]",
                "[Copy blast --load]",
                "ArrowRight",
                "ArrowLeft",
                "e.code === 'Space'",
            ]:
                self.assertIn(required_label, html_text)

    def test_capture_previews_invokes_blast_and_image_preview_thumbnails(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            sim_bin = root / "walking_lab.exe"
            blast_bin = root / "blast.exe"
            sim_bin.write_bytes(b"sim")
            blast_bin.write_bytes(b"blast")
            seen = []

            def fake_run(cmd, log, timeout, env):
                seen.append(cmd)
                if cmd[0] == str(sim_bin):
                    snap_dir = Path(cmd[cmd.index("--snapshot-dir") + 1])
                    (snap_dir / "stairs-strider-start.bin").write_bytes(b"snap")
                    json_out = Path(cmd[cmd.index("--json-out") + 1])
                    trace_out = Path(cmd[cmd.index("--trace-out") + 1])
                    json_out.write_text(json.dumps(make_summary()), encoding="utf-8")
                    trace_out.write_text(json.dumps(make_trace_fixture()), encoding="utf-8")
                    return 0, 0.01, ""
                if cmd[0] == str(blast_bin):
                    self.assertIn("--paused", cmd)
                    self.assertIn("--profile-background", cmd)
                    self.assertEqual(cmd[cmd.index("--compute-workers") + 1], "4")
                    self.assertEqual(cmd[cmd.index("--fps-limit") + 1], "200")
                    stage_dir = Path(cmd[cmd.index("--capture") + 1])
                    self.assertTrue(stage_dir.name.startswith("_shot_"))
                    stage_dir.mkdir(parents=True, exist_ok=True)
                    (stage_dir / "0000.png").write_bytes(b"fake-png")
                    return 0, 0.02, ""
                if "image-preview.py" in cmd[1]:
                    for png_arg in cmd[2:]:
                        p = Path(png_arg)
                        self.assertTrue(p.is_file())
                        p.with_name(f"{p.stem}.preview.jpg").write_bytes(b"fake-jpg")
                    return 0, 0.01, ""
                raise AssertionError(f"Unexpected command: {cmd}")

            out_dir = root / "out"
            # Pre-create a stale directory at captures_dir/stairs-strider-start.png to ensure cleanup works
            stale_png_dir = out_dir / "previews" / "stairs-strider-start.png"
            stale_png_dir.mkdir(parents=True, exist_ok=True)
            (stale_png_dir / "0001.png").write_bytes(b"stale")
            html_dir = root / "html"
            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run):
                rc = lab.main([
                    "--binary", str(sim_bin),
                    "--blast-binary", str(blast_bin),
                    "--out", str(out_dir),
                    "--html", str(html_dir),
                    "--capture-previews",
                    "--quiet",
                ])
            self.assertEqual(rc, 0)
            self.assertEqual(len(seen), 3)
            self.assertTrue((html_dir / "stairs-strider-start.preview.jpg").is_file())
            self.assertFalse((html_dir / "stairs-strider-start.png").exists())
            self.assertTrue((out_dir / "previews" / "contact-sheet.html").is_file())
            html_text = (html_dir / "index.html").read_text(encoding="utf-8")
            self.assertIn("stairs-strider-start.preview.jpg", html_text)

    def test_parallel_capture_previews_caps_concurrency_at_two_and_writes_contact_sheet(self):
        import threading
        import time as _time

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            snap_dir = root / "snaps"
            snap_dir.mkdir()
            snap_names = [
                "stairs-strider-start.bin",
                "stairs-strider-t120.bin",
                "stairs-strider-peak-tilt.bin",
                "stairs-strider-end.bin",
            ]
            for name in snap_names:
                (snap_dir / name).write_bytes(b"snap-bytes")
            blast_bin = root / "blast.exe"
            blast_bin.write_bytes(b"blast")

            lock = threading.Lock()
            active = 0
            peak_active = 0

            def fake_run(cmd, log, timeout, env):
                nonlocal active, peak_active
                if cmd[0] == str(blast_bin):
                    with lock:
                        active += 1
                        peak_active = max(peak_active, active)
                    _time.sleep(0.04)
                    stage_dir = Path(cmd[cmd.index("--capture") + 1])
                    stage_dir.mkdir(parents=True, exist_ok=True)
                    (stage_dir / "0000.png").write_bytes(b"png")
                    with lock:
                        active -= 1
                    return 0, 0.04, ""
                if "image-preview.py" in cmd[1]:
                    for png_arg in cmd[2:]:
                        p = Path(png_arg)
                        p.with_name(f"{p.stem}.preview.jpg").write_bytes(b"jpg")
                    return 0, 0.01, ""
                raise AssertionError(f"Unexpected cmd: {cmd}")

            summary = make_summary([
                make_run_record(snapshots=[
                    {"path": str(snap_dir / "stairs-strider-peak-tilt.bin"), "tick": 168, "tag": "peak-tilt"}
                ])
            ])
            out_dir = root / "out_parallel"
            with mock.patch.object(lab.fast, "run", side_effect=fake_run):
                previews = lab.capture_snapshot_previews(
                    snap_dir, out_dir, {}, blast_binary=blast_bin, summary=summary
                )
            self.assertEqual(len(previews), 4)
            self.assertEqual(peak_active, 2)

            sheet_path = out_dir / "previews" / "contact-sheet.html"
            self.assertTrue(sheet_path.is_file())
            sheet_html = sheet_path.read_text(encoding="utf-8")
            self.assertIn("#0b131a", sheet_html)
            self.assertNotIn("http://", sheet_html)
            self.assertNotIn("https://", sheet_html)
            self.assertIn("stairs-strider-peak-tilt.preview.jpg", sheet_html)
            self.assertIn("t=168", sheet_html)
            self.assertIn("t=120", sheet_html)
            self.assertIn("Reach: OK", sheet_html)
            self.assertIn("--load", sheet_html)
            self.assertIn("Copy blast --load", sheet_html)


class Wave1TortureGateAndInspectorTests(unittest.TestCase):
    def test_torture_preset_surfaces_all_scenarios_and_walking_gate_forwarding(self):
        self.assertEqual(lab.PRESETS, ("quick", "hard", "all", "torture"))
        expected_scenarios = (
            "solo",
            "squad",
            "crossing",
            "retarget",
            "metronome",
            "pivot",
            "strafe-aim",
            "slalom",
            "stop-reverse-spam",
            "shove-midswing",
            "bridge-2v2",
        )
        self.assertEqual(lab.SCENARIOS, expected_scenarios)
        self.assertEqual(
            lab.RON_TARGETS["walking-gate"],
            ("data/walking-gate.ron", "--walking-gate", "walking_gate"),
        )

        validated_surfaces = lab.validate_csv_tokens(
            "metronome,MetronomeFlat,split-stair,SplitStairRidge,side-slope,CrossSideSlope",
            lab.VALID_SURFACE_TOKENS,
            "--surfaces",
        )
        self.assertIn("split-stair", validated_surfaces)
        self.assertIn("CrossSideSlope", validated_surfaces)

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "walking_lab.exe"
            binary.write_bytes(b"torture-bin")
            gate_ron = root / "custom-walking-gate.ron"
            gate_ron.write_text(
                "(\n"
                "    // Anti-twitch thresholds\n"
                "    commander: (max_teleport_events: 0, min_swing_ticks: 8, max_short_stances: 0),\n"
                "    walker04: (max_teleport_events: 0, min_swing_ticks: 10, max_short_stances: 0),\n"
                ")\n",
                encoding="utf-8",
            )
            mut_scoped = lab.mutate_ron_text(gate_ron.read_text(encoding="utf-8"), "walking-gate", "commander.min_swing_ticks", "9")
            self.assertIn("commander: (max_teleport_events: 0, min_swing_ticks: 9,", mut_scoped)
            self.assertIn("walker04: (max_teleport_events: 0, min_swing_ticks: 10,", mut_scoped)
            mut_unscoped = lab.mutate_ron_text(gate_ron.read_text(encoding="utf-8"), "walking-gate", "max_short_stances", "1")
            self.assertEqual(mut_unscoped.count("max_short_stances: 1"), 2)

            seen_cmds = []

            def fake_run(cmd, log, timeout, env):
                seen_cmds.append(cmd)
                if "--batch" in cmd:
                    batch_in = Path(cmd[cmd.index("--batch") + 1])
                    batch_out = Path(cmd[cmd.index("--batch-out") + 1])
                    payload = json.loads(batch_in.read_text(encoding="utf-8"))
                    out_pts = []
                    for pt in payload["points"]:
                        self.assertIn("walking_gate", pt)
                        self.assertTrue(Path(pt["walking_gate"]).is_file())
                        out_pts.append({"id": pt["id"], "label": pt["label"], "summary": make_summary()})
                    batch_out.write_text(
                        json.dumps({"schema_version": 1, "wall_ms": 5.0, "points": out_pts}),
                        encoding="utf-8",
                    )
                    return 0, 0.01, ""
                json_out = Path(cmd[cmd.index("--json-out") + 1])
                json_out.write_text(json.dumps(make_summary()), encoding="utf-8")
                return 0, 0.01, ""

            parsed_args = lab.build_parser().parse_args(["--walking-gate", str(gate_ron)])
            self.assertIn("data/walking-gate.ron", lab._overridden_stock_relpaths(parsed_args))

            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run):
                for scen in expected_scenarios:
                    seen_cmds.clear()
                    rc = lab.main([
                        "--binary", str(binary),
                        "--out", str(root / f"out_{scen}"),
                        "--preset", "torture",
                        "--scenario", scen,
                        "--walking-gate", str(gate_ron),
                        "--quiet",
                    ])
                    self.assertEqual(rc, 0, f"Scenario {scen} failed")
                    cmd = seen_cmds[0]
                    self.assertEqual(cmd[cmd.index("--preset") + 1], "torture")
                    self.assertEqual(cmd[cmd.index("--walking-gate") + 1], str(gate_ron.resolve()))
                    if scen == "solo":
                        self.assertNotIn("--scenario", cmd)
                    else:
                        self.assertEqual(cmd[cmd.index("--scenario") + 1], scen)

                # Also verify --sweep on walking-gate with --walking-gate base file
                seen_cmds.clear()
                rc_sweep = lab.main([
                    "--binary", str(binary),
                    "--out", str(root / "out_gate_sweep"),
                    "--walking-gate", str(gate_ron),
                    "--sweep", "walking-gate:commander.min_swing_ticks=8,10",
                    "--quiet",
                ])
                self.assertEqual(rc_sweep, 0)
                self.assertIn("--walking-gate", seen_cmds[0])

    def test_hard_gate_failure_on_gate_violations_and_ignore_twitch_gate_opt_out(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / "walking_lab.exe"
            binary.write_bytes(b"gate-bin")
            baseline_path = root / "twitchy-baseline.json"

            twitchy_record = make_run_record(
                surface="MetronomeFlat",
                surface_slug="metronome",
                walker="Commander",
                walker_slug="commander",
                teleport_events=3,
                short_stances=20,
                min_swing_ticks=2,
                subtick_knee_rate_max_dps=1180.0,
                gate_violations=[
                    "teleport_events 3 > 0",
                    "short_stances 20 > 0",
                    "subtick_knee_rate_max_dps 1180.0 > 450",
                ],
            )
            lab.save_baseline(make_summary([twitchy_record]), baseline_path)

            def fake_run(cmd, log, timeout, env):
                json_out = Path(cmd[cmd.index("--json-out") + 1])
                json_out.write_text(json.dumps(make_summary([dict(twitchy_record)])), encoding="utf-8")
                return 0, 0.01, ""

            with mock.patch.object(lab.fast, "validation_slot", side_effect=nullcontext), \
                    mock.patch.object(lab, "bounded_lab_environment", return_value={}), \
                    mock.patch.object(lab.fast, "run", side_effect=fake_run), \
                    mock.patch("sys.stderr", new=io.StringIO()):
                # 1. Standalone --gate fails with exit code 2 on gate_violations
                rc_solo = lab.main([
                    "--binary", str(binary),
                    "--out", str(root / "gate_solo_fail"),
                    "--gate",
                    "--quiet",
                ])
                self.assertEqual(rc_solo, 2)
                m_solo = json.loads((root / "gate_solo_fail/manifest.json").read_text(encoding="utf-8"))
                self.assertFalse(m_solo["gate_passed"])
                self.assertEqual(len(m_solo["gate_failures"]), 3)
                self.assertTrue(any("teleport_events 3 > 0" in f for f in m_solo["gate_failures"]))
                self.assertTrue(any("short_stances 20 > 0" in f for f in m_solo["gate_failures"]))
                self.assertTrue(any("subtick_knee_rate_max_dps 1180.0 > 450" in f for f in m_solo["gate_failures"]))

                # 2. --diff-baseline --gate ALSO hard-fails with exit code 2 even when baseline matches 100%!
                rc_diff = lab.main([
                    "--binary", str(binary),
                    "--out", str(root / "gate_diff_fail"),
                    "--diff-baseline", str(baseline_path),
                    "--gate",
                    "--quiet",
                ])
                self.assertEqual(rc_diff, 2)

                # 3. Explicit --ignore-twitch-gate opts out for legacy archival diffs
                rc_opt_out = lab.main([
                    "--binary", str(binary),
                    "--out", str(root / "gate_diff_opt_out"),
                    "--diff-baseline", str(baseline_path),
                    "--gate",
                    "--ignore-twitch-gate",
                    "--quiet",
                ])
                self.assertEqual(rc_opt_out, 0)

    def test_anti_twitch_diagnostics_6_2bone_ik_promotion_and_biped_xcom_attribution(self):
        # 1. Biped with negative 1-point min_com_margin_mm but healthy positive xcom_margin_mm -> 0 CoM findings
        healthy_biped = make_summary([
            make_run_record(
                surface="SoilGrass",
                surface_slug="soil",
                walker="Commander",
                walker_slug="commander",
                min_com_margin_mm=-485.0,
                xcom_margin_mm=74.0,
            ),
            make_run_record(
                surface="SoilGrass",
                surface_slug="soil",
                walker="Walker04",
                walker_slug="walker04",
                min_com_margin_mm=-610.0,
                xcom_margin_mm=95.0,
            ),
        ])
        self.assertEqual(lab.diagnose_summary(healthy_biped), [])

        # 2. Biped with negative xcom_margin_mm attributes to xcom_margin_mm (NOT min_com_margin_mm)
        unstable_biped = make_summary([
            make_run_record(
                surface="CrossSideSlope",
                surface_slug="side-slope",
                walker="Commander@A",
                walker_slug="commander@a",
                min_com_margin_mm=-490.0,
                xcom_margin_mm=-42.5,
            )
        ])
        biped_findings = lab.diagnose_summary(unstable_biped)
        self.assertEqual(len(biped_findings), 1)
        self.assertEqual(biped_findings[0]["component"], "3-Suspension/CoM")
        self.assertEqual(biped_findings[0]["metric"], "xcom_margin_mm")

        # 3. Full anti-twitch component attributions & 6-2BoneIK severity promotion
        twitch_summary = make_summary([
            make_run_record(
                surface="WaterFordShore",
                surface_slug="water",
                walker="Walker04",
                walker_slug="walker04",
                xcom_margin_mm=40.0,
                teleport_events=4,
                max_foot_step_3d_mm=7380.0,
                swing_reversals=2,
                max_swing_jerk_mm=420.0,
                short_stances=9,
                urgent_lift_share_pct=88.0,
                planted_jumps=3,
                shin_flips=2,
                ext98_ticks_pct=6.5,
                max_knee_delta_swing_deg=64.0,
                subtick_knee_rate_max_dps=1420.0,
                subtick_foot_accel_max_mps2=95.0,
                gate_violations=["shin_flips 2 > 0", "subtick_knee_rate_max_dps 1420 > 220"],
            )
        ])
        findings = lab.diagnose_summary(twitch_summary)
        by_comp = {f["component"]: f for f in findings}
        self.assertEqual(by_comp["5-FootAnchor/6-2BoneIK"]["severity"], "error")
        self.assertEqual(by_comp["5-FootAnchor/6-2BoneIK"]["metric"], "teleport_events")
        self.assertEqual(by_comp["4-Gait/Retarget"]["severity"], "error")
        self.assertEqual(by_comp["4-Gait/Retarget"]["metric"], "swing_reversals")
        self.assertEqual(by_comp["4-Gait/Phase"]["severity"], "error")
        self.assertEqual(by_comp["4-Gait/Phase"]["metric"], "short_stances")
        self.assertEqual(by_comp["5-FootAnchor"]["severity"], "error")
        self.assertEqual(by_comp["5-FootAnchor"]["metric"], "planted_jumps")
        self.assertEqual(by_comp["6-2BoneIK"]["severity"], "error")
        self.assertEqual(by_comp["7-SubTick200FPS"]["severity"], "error")
        self.assertEqual(by_comp["7-SubTick200FPS"]["metric"], "subtick_knee_rate_max_dps")

        # Verify 6-2BoneIK also promotes to error via IK gate_violation even when shin_flips=0 & ext98<=3%
        ik_gate_only = make_summary([
            make_run_record(
                walker="Commander",
                walker_slug="commander",
                xcom_margin_mm=50.0,
                max_knee_delta_swing_deg=26.0,
                ext98_ticks_pct=1.5,
                gate_violations=["max_knee_delta_swing_deg 26.0 > 22"],
            )
        ])
        ik_f = [f for f in lab.diagnose_summary(ik_gate_only) if f["component"] == "6-2BoneIK"]
        self.assertEqual(len(ik_f), 1)
        self.assertEqual(ik_f[0]["severity"], "error")

    def test_pareto_score_summary_report_and_diff_anti_twitch_columns(self):
        smooth = make_summary([
            make_run_record(
                surface="MetronomeFlat",
                surface_slug="metronome",
                walker="Commander",
                walker_slug="commander",
                mean_spd_pct=86.0,
                teleport_events=0,
                swing_reversals=0,
                short_stances=0,
                min_swing_ticks=9,
                subtick_knee_rate_max_dps=210.0,
                ext98_ticks_pct=0.0,
                xcom_margin_mm=65.0,
                gate_violations=[],
            )
        ])
        twitchy = make_summary([
            make_run_record(
                surface="MetronomeFlat",
                surface_slug="metronome",
                walker="Commander",
                walker_slug="commander",
                mean_spd_pct=94.0,
                teleport_events=2,
                swing_reversals=3,
                short_stances=14,
                min_swing_ticks=2,
                subtick_knee_rate_max_dps=1100.0,
                ext98_ticks_pct=12.0,
                xcom_margin_mm=30.0,
                gate_violations=["teleport_events 2 > 0", "short_stances 14 > 0"],
            )
        ])
        s_smooth = lab.score_summary(smooth)
        s_twitchy = lab.score_summary(twitchy)
        self.assertTrue(s_smooth["feasible"])
        self.assertFalse(s_twitchy["feasible"])
        self.assertGreater(s_smooth["quality_score"], s_twitchy["quality_score"])

        # Even without gate_violations, continuous penalties favor low-twitch kinematics
        no_viol_twitchy = make_summary([
            make_run_record(
                mean_spd_pct=90.0,
                teleport_events=1,
                swing_reversals=2,
                short_stances=5,
                subtick_knee_rate_max_dps=680.0,
                ext98_ticks_pct=4.0,
                gate_violations=[],
            )
        ])
        self.assertGreater(s_smooth["quality_score"], lab.score_summary(no_viol_twitchy)["quality_score"])

        report = lab.format_summary_report(twitchy, lab.diagnose_summary(twitchy))
        for col in ("Telep", "SwRev", "ShStn", "MinSw", "SwKn°/s", "GateViol"):
            self.assertIn(col, report)
        self.assertIn("gate_violations=2", report)

        diff = lab.diff_summaries(twitchy, smooth)
        self.assertEqual(diff["cases"][0]["Δteleport_events"], -2)
        self.assertEqual(diff["cases"][0]["Δswing_reversals"], -3)
        self.assertEqual(diff["cases"][0]["Δshort_stances"], -14)
        self.assertEqual(diff["cases"][0]["Δmin_swing_ticks"], 7)
        self.assertEqual(diff["cases"][0]["Δgate_violations"], -2)
        self.assertEqual(diff["totals_delta"]["Δtotal_gate_violations"], -2)
        diff_table = lab.format_diff_table(diff)
        for col in ("Telep", "SwRev", "ShStn", "MinSw", "SwKn°/s", "GateViol"):
            self.assertIn(col, diff_table)

    def test_inspector_twitch_flag_rendering_and_node_check_js_syntax(self):
        import re as _re
        import shutil as _shutil
        import subprocess as _subprocess

        trace = make_trace_fixture(case_key="MetronomeFlat/Commander")
        trace["cases"][0]["frames"][2]["twitch_flag"] = 1
        trace["cases"][0]["frames"][2]["twitch_reason"] = "teleport L0 1850mm"
        trace["cases"][0]["frames"][4]["legs"][0]["knee_deg"] = 112.0  # >30 deg single-tick knee delta fallback

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            bundle = lab.write_inspector_bundle(trace, root / "insp", summary=make_summary())
            html_text = Path(bundle["html"]).read_text(encoding="utf-8")
            svg_text = Path(bundle["svg"]).read_text(encoding="utf-8")

            self.assertIn('id="jumpNextTwitch"', html_text)
            self.assertIn("[Next Twitch]", html_text)
            self.assertIn('id="jumpPeakSwingKneeDps"', html_text)
            self.assertIn("[Peak Swing Knee °/s]", html_text)
            self.assertIn("frameTwitchInfo", html_text)
            self.assertIn("#ff2e4c", html_text)
            self.assertIn('class="twitch-marker"', svg_text)
            import xml.etree.ElementTree as ET
            ET.fromstring(svg_text)

            scripts = _re.findall(r"<script>([\s\S]*?)</script>", html_text)
            self.assertEqual(len(scripts), 1)
            js_file = root / "inspector_check.js"
            js_file.write_text(scripts[0], encoding="utf-8")

            node_exe = _shutil.which("node")
            self.assertIsNotNone(node_exe, "node executable expected on PATH for JS syntax verification")
            proc = _subprocess.run(
                [node_exe, "--check", str(js_file)],
                capture_output=True,
                encoding="utf-8",
                timeout=15,
            )
            self.assertEqual(proc.returncode, 0, f"node --check failed:\n{proc.stderr}")

            harness_js = root / "run_inspector_dom_stub.js"
            harness_js.write_text(
                r"""
const fs = require('fs');
const fills = [];
function makeCtx() {
  return {
    fillStyle: '',
    strokeStyle: '',
    lineWidth: 1,
    font: '',
    clearRect() {},
    fillRect(x, y, w, h) { fills.push({ fill: this.fillStyle, x, y, w, h }); },
    fillText() {},
    beginPath() {},
    moveTo() {},
    lineTo() {},
    closePath() {},
    stroke() {},
    fill() {},
    arc() {},
    setLineDash() {},
  };
}
const els = new Map();
function getEl(id) {
  if (!els.has(id)) {
    const listeners = {};
    els.set(id, {
      id,
      value: '0',
      max: '0',
      textContent: '',
      disabled: false,
      width: 1380,
      height: 200,
      children: [],
      classList: { add() {}, remove() {}, toggle() {} },
      appendChild(ch) { this.children.push(ch); return ch; },
      addEventListener(ev, fn) { (listeners[ev] = listeners[ev] || []).push(fn); },
      click() { (listeners.click || []).forEach(fn => fn({})); },
      getContext() { return makeCtx(); },
      getBoundingClientRect() { return { left: 0, width: 1380 }; },
    });
  }
  return els.get(id);
}
global.document = {
  getElementById: getEl,
  createElement: (tag) => getEl('dyn_' + tag + '_' + Math.random()),
  createTextNode: (txt) => ({ textContent: txt }),
  body: { appendChild() {}, removeChild() {} },
  execCommand() {},
};
global.window = { addEventListener() {} };
global.navigator = {};
global.setInterval = () => 0;

eval(fs.readFileSync(process.argv[2], 'utf8'));

const hasCrimson = fills.some(f => f.fill === '#ff2e4c' && f.y <= 2);
getEl('jumpNextTwitch').click();
const status1 = getEl('jumpStatus').textContent;
const tick1 = getEl('tickSlider').value;
getEl('jumpNextTwitch').click();
const status2 = getEl('jumpStatus').textContent;
const tick2 = getEl('tickSlider').value;
getEl('jumpPeakSwingKneeDps').click();
const statusSwing = getEl('jumpStatus').textContent;
console.log(JSON.stringify({
  hasCrimson,
  eventMeta: getEl('eventMeta').textContent,
  tick1,
  status1,
  tick2,
  status2,
  statusSwing,
}));
""",
                encoding="utf-8",
            )
            dom_proc = _subprocess.run(
                [node_exe, str(harness_js), str(js_file)],
                capture_output=True,
                encoding="utf-8",
                timeout=15,
            )
            self.assertEqual(dom_proc.returncode, 0, f"Inspector JS runtime failed:\n{dom_proc.stderr}")
            dom_out = json.loads(dom_proc.stdout.strip())
            self.assertTrue(dom_out["hasCrimson"])
            self.assertIn("Twitches: 3", dom_out["eventMeta"])
            self.assertEqual(dom_out["tick1"], "2")
            self.assertIn("teleport L0 1850mm", dom_out["status1"])
            self.assertEqual(dom_out["tick2"], "4")
            self.assertIn("L0 Δknee 54.0°", dom_out["status2"])
            self.assertTrue(dom_out["statusSwing"].startswith("Peak Swing Knee: L0 "))

    def test_replay_and_balance_gate_distinguishes_missing_roundtrip_legacy_and_full_replay(self):
        # 1. Review 717 #11 exact reproducer: report missing replay & balance fields MUST NOT pass gate.
        minimal_missing = {"schema_version": 1, "runs": [{"reached": True}]}
        norm_missing = lab.normalize_summary(minimal_missing)
        self.assertEqual(norm_missing["totals"]["replay_status"], "missing")
        self.assertFalse(norm_missing["totals"]["all_matter_balanced"])
        self.assertFalse(norm_missing["totals"]["all_replays_passed"])
        ok_missing, fails_missing = lab.evaluate_gate(minimal_missing)
        self.assertFalse(ok_missing)
        self.assertIn("all_matter_balanced is False", fails_missing)
        self.assertTrue(any("replay_status=missing" in f for f in fails_missing))

        # 2. Short round_trip_only (0 compared steps) is distinguished and rejected when replay is claimed.
        round_trip = {
            "schema_version": 1,
            "replay_check": True,
            "runs": [make_run_record(ticks_simulated=20, replay_status="round_trip_only", replay_steps=0)],
        }
        norm_rt = lab.normalize_summary(round_trip)
        self.assertEqual(norm_rt["totals"]["replay_status"], "round_trip_only")
        self.assertEqual(norm_rt["totals"]["replay_compared_steps"], 0)
        ok_rt, fails_rt = lab.evaluate_gate(round_trip)
        self.assertFalse(ok_rt)
        self.assertTrue(any("replay_status=round_trip_only" in f for f in fails_rt))

        # 3. Mechanical-only check (replay_check=False -> replay_status='not_run') passes mechanical gate,
        #    but fails when require_replay=True.
        mech_only = {
            "schema_version": 1,
            "replay_check": False,
            "runs": [make_run_record(replay_status="not_run", replay_steps=0)],
        }
        norm_mech = lab.normalize_summary(mech_only)
        self.assertEqual(norm_mech["totals"]["replay_status"], "not_run")
        ok_mech, fails_mech = lab.evaluate_gate(mech_only)
        self.assertTrue(ok_mech, f"unexpected mechanical gate failures: {fails_mech}")
        ok_mech_req, _ = lab.evaluate_gate(mech_only, require_replay=True)
        self.assertFalse(ok_mech_req)

        # 4. Legacy v1 JSON (replay_passed=True, no replay_status, ticks_simulated=420 -> 375 steps) -> 'legacy_passed'.
        legacy = {
            "schema_version": 1,
            "replay_check": True,
            "runs": [make_run_record(ticks_simulated=420)],
        }
        norm_leg = lab.normalize_summary(legacy)
        self.assertEqual(norm_leg["totals"]["replay_status"], "legacy_passed")
        self.assertEqual(norm_leg["totals"]["replay_compared_steps"], 375)
        self.assertEqual(lab.evaluate_gate(legacy), (True, []))

        # 5. Full explicit replay (replay_status='passed', replay_steps=180) -> 'passed'.
        full_rep = {
            "schema_version": 1,
            "replay_check": True,
            "runs": [make_run_record(replay_status="passed", replay_steps=180)],
        }
        norm_full = lab.normalize_summary(full_rep)
        self.assertEqual(norm_full["totals"]["replay_status"], "passed")
        self.assertEqual(norm_full["totals"]["replay_compared_steps"], 180)
        self.assertEqual(lab.evaluate_gate(full_rep), (True, []))

    def test_paired_manifest_publication_validates_keys_hashes_replays_and_r717_audit(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)

            def write_suite_dir(sub, binary_sha, runs, replay_check=True):
                d = root / sub
                d.mkdir(parents=True, exist_ok=True)
                s_raw = {
                    "schema_version": 1,
                    "scenario": "bridge-2v2",
                    "replay_check": replay_check,
                    "runs": runs,
                }
                (d / "summary.json").write_text(json.dumps(s_raw), encoding="utf-8")
                (d / "manifest.json").write_text(
                    json.dumps({
                        "schema_version": 1,
                        "scenario": "bridge-2v2",
                        "binary_sha256": binary_sha,
                        "summary_json": str(d / "summary.json"),
                    }),
                    encoding="utf-8",
                )
                return d

            # Overlapping surface_slug across 'solo-all' and 'solo-torture' is allowed and preserved in suite ID.
            c1 = write_suite_dir(
                "solo-all-classical",
                "sha-same",
                [
                    make_run_record(surface_slug="sand", walker_slug="strider@w", reached=True, arrival_tick=300, stall_ticks=20, replay_status="passed", replay_steps=200),
                    make_run_record(surface_slug="sand", walker_slug="spider@e", reached=False, arrival_tick=None, stall_ticks=120, replay_status="passed", replay_steps=200),
                ],
            )
            h1 = write_suite_dir(
                "solo-all-hybrid",
                "sha-same",
                [
                    make_run_record(surface_slug="sand", walker_slug="strider@w", reached=True, arrival_tick=260, stall_ticks=10, replay_status="passed", replay_steps=200),
                    make_run_record(surface_slug="sand", walker_slug="spider@e", reached=True, arrival_tick=480, stall_ticks=30, replay_status="passed", replay_steps=200),
                ],
            )
            c2 = write_suite_dir(
                "solo-torture-classical",
                "sha-same",
                [make_run_record(surface_slug="sand", walker_slug="strider@w", reached=True, arrival_tick=310, stall_ticks=15, replay_status="passed", replay_steps=200)],
            )
            h2 = write_suite_dir(
                "solo-torture-hybrid",
                "sha-same",
                [make_run_record(surface_slug="sand", walker_slug="strider@w", reached=False, arrival_tick=None, stall_ticks=90, replay_status="passed", replay_steps=200)],
            )

            rep = lab.publish_paired_directory(root)
            self.assertEqual(rep["total_rows"], 3)
            self.assertEqual(rep["transitions"], {"both_reached": 1, "only_hybrid": 1, "only_classical": 1, "both_missed": 0})
            self.assertEqual(rep["classical_groups_all_reached"], 1)
            self.assertEqual(rep["hybrid_groups_all_reached"], 1)
            self.assertEqual(rep["group_orders"][0]["hybrid_last_arrival_tick"], 480)
            md = lab.format_paired_publication_markdown(rep)
            self.assertIn("`solo-all`", md)
            self.assertIn("`solo-torture`", md)

            # Reject binary_sha256 mismatch
            bad_bin = write_suite_dir("bad-hybrid", "sha-other", [make_run_record(surface_slug="sand", walker_slug="strider@w", replay_status="passed", replay_steps=50)])
            with self.assertRaisesRegex(ValueError, "Mismatched binary_sha256"):
                lab.compare_paired_manifests([("s1", c2, bad_bin)])

            # Reject duplicate key within a suite
            dup = write_suite_dir(
                "dup-cls",
                "sha-same",
                [
                    make_run_record(surface_slug="sand", walker_slug="strider@w", replay_status="passed", replay_steps=50),
                    make_run_record(surface_slug="sand", walker_slug="strider@w", replay_status="passed", replay_steps=50),
                ],
            )
            with self.assertRaisesRegex(ValueError, "Duplicate run key"):
                lab.compare_paired_manifests([("dup", dup, h2)])

        # If archival out/r717-audit is present locally, verify exact Review 717 #18 numbers (510/516 vs 503/516, +8/-1/5, 11889 vs 15555)
        # AND confirm strict replay enforcement flags the failed archival squad-all replay!
        archival = Path(__file__).resolve().parent.parent / "out" / "r717-audit"
        if archival.is_dir():
            with self.assertRaisesRegex(ValueError, "Unverified replay"):
                lab.publish_paired_directory(archival, require_replay=True)
            r717 = lab.publish_paired_directory(archival, require_replay=False)
            self.assertEqual(r717["total_rows"], 516)
            self.assertEqual(r717["hybrid_reached"], 510)
            self.assertEqual(r717["classical_reached"], 503)
            self.assertEqual(r717["transitions"]["only_hybrid"], 8)
            self.assertEqual(r717["transitions"]["only_classical"], 1)
            self.assertEqual(r717["transitions"]["both_missed"], 5)
            self.assertEqual(r717["hybrid_stalls"], 11889)
            self.assertEqual(r717["classical_stalls"], 15555)


if __name__ == "__main__":
    unittest.main()
