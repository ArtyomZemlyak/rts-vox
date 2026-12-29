"""Bounded, GPU-free checks against the real engine. Python standard library only.

Build each libtest once; select from its actual inventory; never accept 0 tests.
The sim-test profile optimizes execution without release's whole-program link.
"""
import argparse
import ctypes
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]


def windows_shell():
    for name in ("pwsh", "powershell"):
        executable = shutil.which(name)
        if executable:
            return executable
    raise RuntimeError("PowerShell is required for scripts/cargo-local.ps1 on Windows")


def cargo_local_command():
    return [windows_shell(), "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
            str(ROOT / "scripts/cargo-local.ps1")]


# Run the same command, save and ore-exclusion cases against both catalogs.
RAIL_SIM_FILTERS = [
    "rail_tests::", "rail_placement_tests::", "rail_command_checkpoint_tests::", "rail::clearance::",
    "rail::berth::tests::",
    "survey_disc::", "hopper_moves_change_available_ore", "beacon_excludes_corner_ore",
    "autonomous_quarry_region", "strata_conversions_energy_boost_and_train_hopper",
    "rail_preview_grades_keep_the_parent_ramp_on_both_sides_of_a_switch",
]

# The optional Foundry catalog adds a header and can change the physical
# voxel pitch. Exercise the same byte corruption and mass tests with both.
TUNING_FILTERS = [
    "material_tuning::tests::", "motion_tuning::tests::", "debris_tuning::tests::",
    "weapon_configuration_snapshot_owns", "weapon_configuration_applied_snapshot_rejects",
    "coarse_continuation_tests::", "coarse_budget_tests::",
    "wet_ground_wakes_once_across_a_full_scene_snapshot",
]

# Keep both footprints and both voxel pitches in the impulse replay.
HULL_IMPULSE_FILTERS = [
    "hull_pressure_uses_body_volume_for_equal_regions_and_preserves_point_samples",
    "a_shell_beside_a_target_shoves_it_and_the_snapshot_keeps_the_shove",
    "blast_shove_reaches_the_next_tank_and_replays_after_a_snapshot",
    "head_on_driving_contact_is_slot_independent",
    "a_driving_tank_pushes_a_parked_tank_without_overlap_or_replay_drift",
    "passive_convoy_contact_uses_the_targets_velocity_before_its_brakes",
    "two_refused_hulls_price_the_same_closing_speed_only_once",
    "a_convoy_contact_uses_its_closing_speed",
    "solo_shooter_and_target_exchange_contact_shove",
    "a_damaged_tank_shoved_into_a_crater_lands_without_entering_another_hull",
    "tracked_motor_gain_does_not_spend_external_momentum",
    "a_burst_beside_a_parked_tank_shoves_and_rocks_it",
    "a_concrete_wall_spends_the_shove_without_a_hull_contact",
    "pre_47_active_bursts_restore_with_their_legacy_contact_semantics",
]

COLONY_FILTERS = ["blast::mycelium::", "blast::symbiosis::", "blast::colony::"]

SUITES = {
    "mycelium": [
        ("sim-core", "lib", COLONY_FILTERS),
        ("sim-core", "lib", COLONY_FILTERS, ("foundry",)),
    ],
    "hull-impulse": [
        ("sim-core", "lib", HULL_IMPULSE_FILTERS),
        ("sim-core", "lib", HULL_IMPULSE_FILTERS, ("foundry",)),
    ],
    "tuning-snapshots": [
        ("sim-core", "lib", TUNING_FILTERS),
        ("sim-core", "lib", TUNING_FILTERS, ("foundry",)),
    ],
    "railway": [
        ("fx", "lib", ["rail::tests::"]),
        ("modding", "lib", ["rail::"]),
        ("voxel", "lib", ["lower_floor_clearance", "all_rail_templates_seat", "locomotive_banks_fit"]),
        ("nav", "lib", ["probe_with_underpass_ref", "coarse_search_underpass"]),
        ("sim-core", "lib", RAIL_SIM_FILTERS),
        ("sim-core", "lib", RAIL_SIM_FILTERS, ("foundry",)),
        ("render", "lib", ["registered_foundry_models_bind_validate_and_render_damaged",
                           "fleet_mounts_match_exact_occupied_cells_on_the_correct_rigid_body"]),
        ("render", "bin:blast", ["rail::tests::", "rail::controls::", "rail_shell_",
                                  "fixed_catalogue_has_one_owner_independent_of_projection",
                                  "beacon_and_quarry_use_the_actual_range",
                                  "depot_timer_advances_without_faking", "depot_card_tracks_the_actual_host",
                                  "depot_wait_replaces_the_timer"]),
    ],
    "expedition": [
        ("sim-core", "lib", ["expedition::tests::"]),
        ("sim-core", "lib", ["expedition::tests::"], ("foundry",)),
        ("render", "bin:blast", ["expedition_"]),
    ],
    "ml-ui": [("render", "bin:blast", ["training::"])],
    "geo-scan": [("render", "bin:blast", ["geo_scan::", "beacon_and_quarry_use_the_actual_range"])],
    "ui-animation": [("render", "bin:blast", ["ui_motion::", "optical_ui::tests::",
                       "construction::production_hud::tests::"])],
    "walking-render": [("render", "lib", ["gait::tests::"]),
                       ("render", "bin:blast", ["hermite_curved_turn", "subtick_foot_swing_arc"])],
    "walking-surfaces": [("sim-core", "lib", ["all_walkers_traverse_forest_hills_and_craters_smoothly",
                           "all_walkers_traverse_all_12_surfaces_smoothly"])],
    "walking-blasts": [("sim-core", "lib", ["walking_blast_tests::"]),
                       ("nav", "lib", ["support_route_change_tests::"])],
    "supports": [("sim-core", "lib", ["gait::tests::support_", "live_support_tests::",
                    "support_catalogue_tracks_real", "support_identity_events_do_not", "support_range_snapshot",
                    "rubble_floor_proofs_follow_edits_geometry_and_source_compaction",
                    "rubble_row_cache_invalidates_cover_geometry_and_removed_maximum",
                    "rubble_span_rows_match_cell_enumeration_with_covers_and_reused_storage"]),
                 ("nav", "lib", ["vehicle::support::tests::"]),
                 ("modding", "lib", ["walking_terrain::tests::"])],
    "movement-quick": [("sim-core", "lib", ["gait::tests::",
                    "walker_finishes_the_last_clear_metres_",
                    "walker_retry_after_loading_uses_saved_block_",
                    "a_dry_reachable_pocket_resumes_recovery_",
                    "tracked_recovery_", "a_hull_refused_astern_escapes_ahead",
                    "tracked_motor_gain_does_not_spend_external_momentum",
                    "a_burst_beside_a_parked_tank_shoves_and_rocks_it",
                    "a_concrete_wall_spends_the_shove_without_a_hull_contact",
                    "commander_reverses_through_forest_pebbles_and_a_gentle_hill",
                    "walkers_cross_small_stairs_both_ways_and_still_start_immediately",
                    "walkers_keep_moving_across_small_reclaim_and_a_new_crater"]),
                 ("nav", "lib", ["walking_detail_tests::"]),
                 ("modding", "lib", ["walking_gate::tests::"])],
    "smoke": [("sim-core", "lib", ["gait::tests::"]),
              ("harness", "test:architecture", [""]),
              ("harness", "test:docs", [""])],
    "movement": [("sim-core", "lib", ["height_tests::", "tracked_motion_tests::",
                    "tracked_recovery_", "a_hull_refused_astern_escapes_ahead",
                    "tracked_motor_gain_does_not_spend_external_momentum",
                    "a_burst_beside_a_parked_tank_shoves_and_rocks_it",
                    "a_concrete_wall_spends_the_shove_without_a_hull_contact",
                    "traffic_index::tests::", "gait::tests::", "biped_support_tests::",
                    "body_inertia_tests::", "leg_clearance_tests::",
                    "prepared_ground_and_deferred_feet_match_serial_motion_across_workers"]),
                 ("nav", "lib", ["walking_detail_tests::"])],
    "ai": [("sim-core", "lib", ["enemy_ai_move_orders_keep_firing_for_every_chassis",
             "economic_ai::tests::", "ai_frame::tests::", "battle_ai_ml_tests::"])],
    "ml": [("sim-core", "lib", ["walking_ml_tests::", "battle_ai_ml_tests::"]),
           ("modding", "lib", ["walking_ml::tests::", "battle_ai_ml::tests::", "ml_gpu::tests::"])],
    "craters": [("sim-core", "lib", ["multi_crater_tests::", "nuclear_crater_tests::",
             "crater_route_reacts_before_contact", "crater_route_ignores_remote_edits",
             "crater_route_detours_a_new_deep_pit",
             "different_work_budgets_produce_the_same_crater",
             "a_capture_cut_into_slices_leaves_the_same_crater",
             "a_tank_falls_to_the_floor_of_a_real_explosion_crater",
             "a_shell_crater_in_flat_soil_is_round",
             "small_fragment_pool_pulverises_or_defers_without_changing_the_crater",
             "wave_phase_capacity_preserves_mixed_ground_claims_and_partial_confirmation",
             "canister_salvo_destruction_lands_within_five_ticks",
             "canister_salvo_digs_less_soil_and_still_finishes",
             "lab_physics_actual_buried_detonation_keeps_replay_and_energy_bounds"])],
    "docs": [("harness", "test:docs", [""])],
    "architecture": [("harness", "test:architecture", [""])],
    "scenes": [("demo", "test:scenes", ["match"])],
    "foundry": [
        ("render", "lib", ["v2_validates_mips_and_expands_without_bc",
                           "armor_ext_grain_matches_showcase", "world_props::",
                           "model::polygon::foundry::", "foundry_skoba_variant_binding"]),
        ("sim-core", "lib", [
            "blast::foundry::",
            "foundry_joints::",
            "foundry_upgrade_tests::",
            "snapshots_enforce_foundry_envelope_and_fingerprint",
            "linked_parts_explicit_off_and_on_replay_equivalence",
            "oblique_foundry_legs_are_intact_and_sever_on_valid_plane_cut",
            "kupel_demo_tests::",
            "a_producer_turns_stock_and_time_into_a_unit",
            "a_restore_mid_haul_continues_bit_for_bit",
            "bounded_quarry_probe_reports_real_voxel_throughput",
            "rigid_axle_",
        ], ("foundry",)),
        ("modding", "lib", [
            "foundry::tests::",
            "linked_parts_tests::",
        ], ("foundry",)),
    ],
}


def digest(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def source_hash():
    """Include compile inputs, including include_str/include_bytes assets and untracked Rust/WGSL files."""
    paths = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "scripts/cargo-local.ps1"]
    paths += [ROOT / name for name in ("rust-toolchain", "rust-toolchain.toml") if (ROOT / name).exists()]
    data_exts = {".ron", ".rgba", ".png", ".svg", ".ttf", ".bin", ".txt", ".vox", ".vxp", ".vxm", ".vxf", ".tile", ".json", ".in"}
    # Both patched Bevy crates are path dependencies. Editing their local
    # shading or camera code leaves Cargo.lock and crates/ unchanged.
    code_exts = {".rs", ".toml", ".wgsl"}
    for folder, extensions in [("crates", code_exts), ("patches", code_exts),
                               ("data", data_exts), (".cargo", {".toml"})]:
        base = ROOT / folder
        if not base.exists():
            continue
        for directory, dirs, files in os.walk(base):
            dirs[:] = sorted(d for d in dirs if d not in {"target", ".git"})
            paths.extend(Path(directory) / f for f in files if Path(f).suffix.lower() in extensions)
    # Compile-time inputs may also sit outside crates/data (e.g. docs/ canon).
    # Include literal include_str/include_bytes inputs as well. Cargo remains
    # authoritative for dynamic macros and external toolchain inputs.
    for path in list(paths):
        if path.suffix == ".rs":
            for relative in re.findall(r'include_(?:str|bytes)!\s*\(\s*"([^"\\]+)"\s*\)',
                                       path.read_text(encoding="utf-8")):
                included = (path.parent / relative).resolve()
                if included.is_relative_to(ROOT) and included.is_file():
                    paths.append(included)
    h = hashlib.sha256()
    for path in sorted(set(paths)):
        h.update(path.relative_to(ROOT).as_posix().encode())
        h.update(bytes.fromhex(digest(path)))
    return h.hexdigest()


def build_environment(env):
    """Compiler/profile overrides are inputs too, including an alternate toolchain."""
    names = {"RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTUP_TOOLCHAIN", "RUSTC", "RUSTC_WRAPPER",
             "RUSTC_WORKSPACE_WRAPPER", "CARGO_BUILD_TARGET", "CARGO_TARGET_DIR", "CARGO_INCREMENTAL"}
    return {k: v for k, v in sorted(env.items()) if k in names or k.startswith("CARGO_PROFILE_")}


def verify_cached(saved, fingerprint, environment):
    if (saved["source_sha256"] != fingerprint or saved.get("build_environment") != environment
            or digest(saved["binary"]) != saved["binary_sha256"]):
        raise ValueError("Cached test binary is stale or changed; rerun without --no-build")


def inventory(text):
    return [line[:-6] for line in text.splitlines() if line.endswith(": test")]


def select_tests(names, filters):
    selected = set()
    for pattern in filters:
        found = [name for name in names if pattern in name]
        if not found:
            raise ValueError(f"Filter matched zero tests: {pattern!r}")
        selected.update(found)
    if not selected:
        raise ValueError("No tests selected")
    return sorted(selected)


def test_command(binary, names, filters, skipped, log, env, limit=32767):
    """Keep the original single libtest run even if an expanded selection
    exceeds the CreateProcessW limit. Verify any compact invocation with
    libtest itself before it can run tests or update the pass cache.
    """
    exact = [str(binary), "--exact", *names, "--test-threads=1"]

    def fits(argv):
        # Same quoting as Popen, including spaces, non-BMP names and final NUL.
        return len(subprocess.list2cmdline(argv).encode("utf-16-le")) // 2 + 1 <= limit

    if limit is None or fits(exact):
        return exact
    # Feed the caller's original substring filters, never invented exclusions.
    # After "--" even a selector beginning with "-" remains a positional filter.
    compact = [str(binary), "--test-threads=1"]
    compact.extend("--skip=" + pattern for pattern in sorted(skipped))
    if "" not in filters:
        compact.extend(["--", *filters])
    probe = [compact[0], "--list", "--format", "terse", *compact[1:]]
    if not fits(probe):
        raise ValueError("Both expanded names and original test filters exceed the command line limit")
    code, _, text = run(probe, log, 30, env)
    if code or sorted(inventory(text)) != sorted(names) or re.search(r": bench(?:mark)?$", text, re.M):
        raise ValueError("Compact command did not enumerate exactly the requested tests")
    return compact


def completed_counts(text, expected):
    matches = re.findall(r"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", text)
    if len(matches) != 1:
        raise ValueError("Missing or ambiguous libtest completion summary")
    passed, failed, ignored = map(int, matches[0])
    if passed + failed + ignored != expected or passed + failed == 0:
        raise ValueError(f"Expected {expected} selected tests, got {passed}/{failed}/{ignored}")
    return dict(passed=passed, failed=failed, ignored=ignored)


def completed_tests(text, names):
    counts = completed_counts(text, len(names))
    rows = re.findall(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)\b", text, re.MULTILINE)
    if len(rows) != len(names) or {n for n, _ in rows} != set(names):
        raise ValueError("Execution log does not contain the exact selected test names")
    if [sum(v == state for _, v in rows) for state in ("ok", "FAILED", "ignored")] != [counts[k] for k in ("passed", "failed", "ignored")]:
        raise ValueError("Per-test results disagree with completion summary")
    return counts


def normalize_entry(entry):
    if len(entry) == 3:
        package, target, filters = entry
        features = ()
    else:
        package, target, filters, features = entry
        features = tuple(sorted(set(features)))
    return package, target, list(filters), features


def suite_entries(suites):
    merged = {}
    for suite in suites or ["smoke"]:
        for entry in SUITES[suite]:
            package, target, filters, features = normalize_entry(entry)
            dest = merged.setdefault((package, target, features), [])
            dest.extend(f for f in filters if f not in dest)
    return [(p, t, filters, feat) for (p, t, feat), filters in merged.items()]


WALKING_GATE_SUITES = (
    "movement-quick",
    "supports",
    "walking-blasts",
    "walking-render",
    "walking-surfaces",
    "architecture",
)
SUITES["walking-gate"] = suite_entries(WALKING_GATE_SUITES)


@contextmanager
def validation_slot():
    """One heavyweight validator per workspace, released by the OS on exit."""
    path = ROOT / "target/validation.lock"
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a+b") as handle:
        if path.stat().st_size == 0:
            handle.write(b"0")
            handle.flush()
        handle.seek(0)
        try:
            if os.name == "nt":
                import msvcrt
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as error:
            raise RuntimeError("Another validation is running in this workspace; retry after it finishes") from error
        try:
            yield
        finally:
            handle.seek(0)
            if os.name == "nt":
                msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
            else:
                fcntl.flock(handle.fileno(), fcntl.LOCK_UN)


def reusable_proof(path, binary_sha, environment, names):
    """Only pure libtests opt in. Preserve actual execution evidence separately."""
    try:
        proof = json.loads(path.read_text(encoding="utf-8"))
        if (proof["binary_sha256"] != binary_sha or proof["environment"] != environment
                or proof["runner_sha256"] != digest(__file__)
                or not set(names).issubset(proof["selected"])):
            return None
        log = path.with_suffix(".log")
        if digest(log) != proof["log_sha256"]:
            return None
        counts = completed_tests(log.read_text(encoding="utf-8"), proof["selected"])
        if counts["failed"] or counts["ignored"] or counts["passed"] != len(proof["selected"]):
            return None
        return proof
    except (OSError, ValueError, KeyError, TypeError):
        return None


def pure_test_selection(package, target, names, features=()):
    if target != "lib" or features:
        return False
    if package in {"nav", "fx"}:
        return True
    # Other SIM tests can read runtime files/environment or produce preview
    # snapshots. Reuse only audited mechanics modules, never an entire crate.
    prefixes = ("gait::tests::", "blast::motion::height_tests::",
                "blast::motion::biped_support_tests::", "blast::motion::body_inertia_tests::",
                "blast::motion::leg_clearance_tests::", "blast::motion::tracked_motion_tests::",
                "blast::motion::tests::prepared_ground_and_deferred_feet_match_serial_motion_across_workers")
    return package == "sim-core" and bool(names) and all(n.startswith(prefixes) for n in names)


def background_limits(priority, allowed):
    """Keep a launcher's stricter constraints; use two logical CPUs at most."""
    if not priority or not allowed:
        raise RuntimeError("Cannot determine inherited background CPU settings")
    mask = 0
    # Prefer the usual 0 and 2, falling back only within the inherited set.
    for _ in range(2):
        remaining = allowed & ~mask
        candidates = (remaining & 5) or remaining
        mask |= candidates & -candidates
    return (0x40 if priority == 0x40 else 0x4000), mask


def background_environment():
    env = os.environ.copy()
    env.setdefault("CARGO_BUILD_JOBS", "2")
    env.update(RAYON_NUM_THREADS="1", RUST_TEST_THREADS="1")
    if os.name == "nt":
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.GetCurrentProcess.restype = ctypes.c_void_p
        kernel.SetPriorityClass.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        kernel.SetProcessAffinityMask.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
        kernel.GetPriorityClass.argtypes = [ctypes.c_void_p]
        kernel.GetPriorityClass.restype = ctypes.c_uint32
        mask_ptr = ctypes.POINTER(ctypes.c_size_t)
        kernel.GetProcessAffinityMask.argtypes = [ctypes.c_void_p, mask_ptr, mask_ptr]
        handle = kernel.GetCurrentProcess()
        process, system = ctypes.c_size_t(), ctypes.c_size_t()
        if not kernel.GetProcessAffinityMask(handle, ctypes.byref(process), ctypes.byref(system)):
            raise ctypes.WinError(ctypes.get_last_error())
        priority, mask = background_limits(kernel.GetPriorityClass(handle), process.value)
        if not kernel.SetPriorityClass(handle, priority) or not kernel.SetProcessAffinityMask(handle, mask):
            raise RuntimeError("Could not apply bounded background CPU settings")
    return env


def run(command, log, timeout, env):
    start = time.perf_counter()
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    with log.open("w", encoding="utf-8") as out:
        p = subprocess.Popen(command, cwd=ROOT, env=env, stdout=out,
                             stderr=subprocess.STDOUT, creationflags=flags)
        try:
            code = p.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            # Only this runner's child and descendants, never another Cargo/game.
            cleanup_note = ""
            if os.name == "nt":
                try:
                    stopped = subprocess.run(
                        ["taskkill", "/PID", str(p.pid), "/T", "/F"],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                        creationflags=flags, timeout=10)
                    if stopped.returncode:
                        cleanup_note = f"; tree cleanup rc={stopped.returncode}, descendant cleanup unverified"
                except (subprocess.TimeoutExpired, OSError) as error:
                    cleanup_note = f"; tree cleanup failed ({type(error).__name__}), descendant cleanup unverified"
            # The Popen handle belongs to this runner: direct termination does
            # not depend on WMI/process enumeration, unlike taskkill /T.
            try:
                if p.poll() is None:
                    p.kill()
                p.wait(timeout=10)
            except (subprocess.TimeoutExpired, OSError) as error:
                raise RuntimeError(
                    f"Timed out after {timeout}s: {log}; child cleanup did not finish"
                    f" ({type(error).__name__}){cleanup_note}") from error
            raise RuntimeError(f"Timed out after {timeout}s: {log}{cleanup_note}")
    elapsed = time.perf_counter() - start
    output = log.read_text(encoding="utf-8", errors="replace")
    return code, elapsed, output


def main():
    # Native test failures can contain Russian diagnostics even when Windows
    # launches Python with a legacy output encoding. Preserve the real failure.
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(errors="backslashreplace")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=SUITES, action="append", help="Repeat to merge suites without duplicate tests")
    parser.add_argument("--package", help="Custom package; requires --filter")
    parser.add_argument("--target", default="lib", help="lib, test:NAME or bin:NAME")
    parser.add_argument("--features", default="", help="Comma-separated Cargo features for custom --package runs")
    parser.add_argument("--filter", action="append", dest="filters")
    parser.add_argument("--skip", action="append", default=[], metavar="NAME",
                        help="Skip matching tests after selection; report names and reject unmatched filters")
    parser.add_argument("--no-build", action="store_true", help="Require verified current cached binary")
    parser.add_argument("--reuse-passed", action="store_true",
                        help="After Cargo validation, reuse recorded passes of identical pure libtests")
    parser.add_argument("--list", action="store_true", help="Resolve exact inventory without running tests")
    parser.add_argument("--out", type=Path, default=ROOT / "out/fast-tests/latest")
    parser.add_argument("--timeout", type=int, default=480, help="Seconds per test process")
    parser.add_argument("--build-timeout", type=int, default=600)
    args = parser.parse_args()
    if args.timeout < 1 or args.build_timeout < 1:
        parser.error("Timeouts must be positive")
    if bool(args.package) != bool(args.filters):
        parser.error("--package and --filter must be used together")
    if args.target != "lib" and not args.target.startswith(("test:", "bin:")):
        parser.error("--target must be lib, test:NAME or bin:NAME")
    if args.reuse_passed and args.no_build:
        parser.error("--reuse-passed requires Cargo validation; omit --no-build")
    if args.package and args.suite:
        parser.error("Use either --suite or --package/--filter")
    if any(not pattern or not pattern.strip() for pattern in args.skip):
        parser.error("Empty --skip pattern is not allowed")
    try:
        with validation_slot():
            return execute(args)
    except (OSError, RuntimeError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1


def execute(args):
    started = time.perf_counter()
    args.out.mkdir(parents=True, exist_ok=True)
    cache = ROOT / "target/fast-test-index"
    cache.mkdir(parents=True, exist_ok=True)
    env = background_environment()
    requested_skips = set(getattr(args, "skip", []))
    matched_skips = set()
    report = dict(schema_version=1, profile="sim-test", headless=True,
                  source_sha256=source_hash(), runner_sha256=digest(__file__),
                  build_environment=build_environment(env), skip_filters=sorted(requested_skips),
                  results=[], success=False)
    report_path = args.out / "test-index.json"
    try:
        if any(not pattern or not pattern.strip() for pattern in requested_skips):
            raise ValueError("Empty --skip pattern is not allowed")
        custom_features = tuple(sorted(f.strip() for f in getattr(args, "features", "").split(",") if f.strip()))
        entries = [(args.package, args.target, args.filters, custom_features)] if args.package else suite_entries(args.suite)
        for package, target, filters, features in entries:
            feat_tag = f"-feat-{'-'.join(features)}" if features else ""
            tag = f"{package}-{target.replace(':', '-')}{feat_tag}"
            record = dict(package=package, target=target, filters=filters)
            if features:
                record["features"] = list(features)
            report["results"].append(record)
            stamp = cache / f"{tag}.json"
            if args.no_build:
                saved = json.loads(stamp.read_text(encoding="utf-8"))
                binary = Path(saved["binary"])
                verify_cached(saved, report["source_sha256"], report["build_environment"])
                record["build_seconds"] = 0
            else:
                command = ["cargo", "test", "--profile", "sim-test", "--offline", "-p", package]
                if features:
                    command += ["--features", ",".join(features)]
                command += ["--lib"] if target == "lib" else ["--" + target.split(":", 1)[0], target.split(":", 1)[1]]
                command += ["--no-run", "--message-format=json"]
                if os.name == "nt":
                    command = cargo_local_command() + command[1:]
                code, seconds, output = run(command, args.out / f"{tag}-build.log", args.build_timeout, env)
                record["build_seconds"] = seconds
                if code:
                    raise RuntimeError(f"Build failed ({code}); see {tag}-build.log")
                artifacts = []
                for line in output.splitlines():
                    try:
                        item = json.loads(line)
                    except ValueError:
                        continue
                    if item.get("reason") == "compiler-artifact" and item.get("executable") and item["profile"].get("test"):
                        artifacts.append(item["executable"])
                if len(set(artifacts)) != 1:
                    raise ValueError(f"Expected one test executable, found {artifacts}")
                binary = Path(artifacts[0])
                if source_hash() != report["source_sha256"]:
                    raise ValueError("Sources changed while building; result cannot be stamped")
                saved = dict(binary=str(binary), binary_sha256=digest(binary),
                             source_sha256=report["source_sha256"], profile="sim-test",
                             build_environment=report["build_environment"])
                stamp.write_text(json.dumps(saved, indent=2), encoding="utf-8")
            record.update(saved)
            code, seconds, output = run([str(binary), "--list", "--format", "terse"],
                                        args.out / f"{tag}-inventory.log", 30, env)
            if code:
                raise RuntimeError("Could not enumerate tests")
            record["inventory_seconds"] = seconds
            names = select_tests(inventory(output), filters)
            skipped = [name for name in names
                       if any(pattern in name for pattern in requested_skips)]
            names = [name for name in names if name not in skipped]
            matched_skips.update(pattern for pattern in requested_skips
                                 if any(pattern in name for name in skipped))
            record["skipped"] = skipped
            record["selected"] = names
            record["selected_count"] = len(names)
            if not names:
                raise ValueError("No tests remain after --skip")
            print(f"{tag}: {len(names)} tests selected, {len(skipped)} skipped; build {record['build_seconds']:.2f}s", flush=True)
            if not args.list:
                can_reuse = pure_test_selection(package, target, names, features)
                proof_path = cache / f"{tag}-passed.json"
                proof = reusable_proof(proof_path, saved["binary_sha256"], report["build_environment"], names) if args.reuse_passed and can_reuse else None
                if proof:
                    evidence = args.out / f"{tag}-reused-proof.json"
                    shutil.copyfile(proof_path, evidence)
                    shutil.copyfile(proof_path.with_suffix(".log"), evidence.with_suffix(".log"))
                    record.update(reused_passed=len(names), evidence=str(proof_path),
                                  evidence_sha256=digest(evidence), test_seconds=0)
                    record["evidence"] = str(evidence.resolve())
                    print(f"  {len(names)} prior passes reused; identical executable and verified execution log", flush=True)
                    continue
                if can_reuse:
                    # A fresh failure/timeout must invalidate an earlier pass.
                    proof_path.unlink(missing_ok=True)
                command = test_command(binary, names, filters, requested_skips,
                                       args.out / f"{tag}-selection.log", env,
                                       limit=32767 if os.name == "nt" else None)
                record["compact_selection"] = "--exact" not in command
                code, seconds, output = run(command, args.out / f"{tag}-tests.log", args.timeout, env)
                record.update(completed_tests(output, names))
                record.update(test_seconds=seconds, exit_code=code)
                print(f"  {record['passed']} passed / {record['failed']} failed / {record['ignored']} ignored in {seconds:.3f}s", flush=True)
                if code or record["failed"]:
                    sys.stdout.buffer.write(output[-6000:].encode("utf-8", errors="replace"))
                    sys.stdout.buffer.write(b"\n")
                    sys.stdout.buffer.flush()
                    raise RuntimeError(f"Tests failed; see {tag}-tests.log")
                if digest(binary) != saved["binary_sha256"] or digest(__file__) != report["runner_sha256"]:
                    raise ValueError("Executable or runner changed during test execution; pass cannot be cached")
                if can_reuse and not record["ignored"]:
                    proof_log = proof_path.with_suffix(".log")
                    proof_log.write_text(output, encoding="utf-8")
                    proof_path.write_text(json.dumps(dict(binary_sha256=saved["binary_sha256"],
                        environment=report["build_environment"], runner_sha256=report["runner_sha256"],
                        selected=names, log_sha256=digest(proof_log),
                        source_report=str(report_path.resolve()), test_seconds=seconds), indent=2), encoding="utf-8")
        if requested_skips != matched_skips:
            missing = sorted(requested_skips - matched_skips)
            raise ValueError(f"Skip filters matched zero selected tests: {missing}")
        if source_hash() != report["source_sha256"]:
            raise ValueError("Sources changed during validation; rerun on a stable tree")
        if digest(__file__) != report["runner_sha256"]:
            raise ValueError("Runner changed during validation")
        for record in report["results"]:
            if digest(record["binary"]) != record["binary_sha256"]:
                raise ValueError("Executable changed during validation")
        report["success"] = True
    except (OSError, ValueError, RuntimeError) as error:
        report["error"] = str(error)
        print(f"ERROR: {error}", file=sys.stderr)
    finally:
        report["total_seconds"] = time.perf_counter() - started
        report_path.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
        print(f"Report: {report_path}", flush=True)
    return 0 if report["success"] else 1


if __name__ == "__main__":
    sys.exit(main())
