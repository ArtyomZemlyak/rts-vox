#!/usr/bin/env python3
"""Score paired RTS skirmishes with a fixed, external Rust worker."""

import argparse
import csv
import json
import math
import os
import re
import subprocess
from collections import defaultdict
from pathlib import Path
from statistics import mean


PROCEDURAL_FAMILIES = ("ridge", "shield", "crossing", "spider", "open")
TANK_BATTLE_FAMILY = "tanks10"
SELECTABLE_FAMILIES = (*PROCEDURAL_FAMILIES, TANK_BATTLE_FAMILY)
PROCEDURAL_ARENA = re.compile(r"(generated|approach)_([a-z][a-z0-9]*)_(\d+)_(\d{2})")


def paired_results(rows):
    arenas = defaultdict(dict)
    for row in rows:
        split, arena, side = row["split"], row["arena"], row["side"]
        sides = arenas[split, arena]
        outcome, utility = int(row["win"]), float(row["score"])
        if side in sides or outcome not in {-1, 0, 1} or not math.isfinite(utility):
            raise ValueError(f"Invalid or duplicate match: {split}/{arena}/{side}")
        sides[side] = (outcome, utility)
    if not arenas:
        raise ValueError("Benchmark produced no matches")
    if any(sides.keys() != {"Allied", "Enemy"} for sides in arenas.values()):
        raise ValueError("Every arena must have one match on each side")
    return arenas


def summarize(rows):
    arenas = paired_results(rows)
    arena_rates = {
        arena: mean((outcome + 1) / 2 for outcome, _ in sides.values())
        for arena, sides in arenas.items()
    }
    rates = list(arena_rates.values())
    outcomes = [outcome for sides in arenas.values() for outcome, _ in sides.values()]
    utilities = [utility for sides in arenas.values() for _, utility in sides.values()]
    arena_utilities = [mean(math.tanh(utility / 400) for _, utility in sides.values()) for sides in arenas.values()]
    worst_third = mean(sorted(rates)[:(len(rates) + 2) // 3])
    worst = min(rates)
    average = mean(rates)
    families = defaultdict(list)
    for (_, arena), value in arena_rates.items():
        layout = PROCEDURAL_ARENA.fullmatch(arena)
        if layout is not None and layout[2] in SELECTABLE_FAMILIES:
            families[layout[1], layout[2]].append(value)
    family_floor = min(map(mean, families.values())) if families else None
    family_floor_score = None
    if family_floor is not None:
        family_floor_score = (
            0.85 * family_floor + 0.10 * worst_third + 0.04 * average + 0.005 * min(arena_utilities)
        )
    return {
        # A quarter point on the weakest pair dominates any gains on stronger pairs.
        "robust_score": worst + 0.1 * average + 0.006 * min(arena_utilities) + 0.004 * mean(arena_utilities),
        "lower_tail_score": worst + 0.12 * worst_third + 0.04 * average + 0.005 * min(arena_utilities),
        "family_floor_score": family_floor_score,
        "worst_family_points": family_floor,
        "worst_arena_points": worst,
        "worst_third_points": worst_third,
        "mean_match_points": average,
        "mean_utility": mean(utilities),
        "wins": outcomes.count(1),
        "draws": outcomes.count(0),
        "losses": outcomes.count(-1),
    }


def verify_families(rows, seed, variants, deployment="close"):
    """One-sided paired sign tests against 0.5 with Holm adjustment over layout families."""
    families = {name: {} for name in PROCEDURAL_FAMILIES}
    prefix = "approach" if deployment == "approach" else "generated"
    for (split, arena), sides in paired_results(rows).items():
        layout = PROCEDURAL_ARENA.fullmatch(arena)
        if (
            split != "HOLDOUT"
            or layout is None
            or layout[1] != prefix
            or int(layout[3]) != seed
            or layout[2] not in families
        ):
            raise ValueError(f"Arena {split}/{arena} is outside the declared verification suite")
        family = families[layout[2]]
        variant = int(layout[4])
        if variant in family:
            raise ValueError(f"Duplicate verification layout {arena}")
        family[variant] = mean((outcome + 1) / 2 for outcome, _ in sides.values())

    results = {}
    for name, family in families.items():
        if family.keys() != set(range(variants)):
            raise ValueError(f"Incomplete layout family {name}")
        points = list(family.values())
        favorable = sum(value > 0.5 for value in points)
        decisive = favorable + sum(value < 0.5 for value in points)
        p_value = sum(math.comb(decisive, k) for k in range(favorable, decisive + 1)) / (2 ** decisive)
        results[name] = {"arena_count": len(points), "worst_points": min(points),
                         "mean_points": mean(points), "favorable_pairs": favorable,
                         "decisive_pairs": decisive, "p_value": p_value}

    adjusted = 0.0
    ascending = sorted(results.values(), key=lambda row: row["p_value"])
    for remaining, row in zip(range(len(ascending), 0, -1), ascending):
        adjusted = max(adjusted, min(1.0, row["p_value"] * remaining))
        row["p_holm"] = adjusted
        row["passed"] = row["worst_points"] >= 0.5 and row["mean_points"] >= 0.65 and adjusted < 0.05
    return {"gate_passed": all(row["passed"] for row in results.values()), "families": results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    parser.add_argument("model", type=Path)
    parser.add_argument("--report", type=Path, default=Path("battle-results.csv"))
    parser.add_argument("--expected-arenas", type=int, required=True)
    parser.add_argument("--arena-seed", type=int)
    parser.add_argument("--arena-family", choices=SELECTABLE_FAMILIES)
    parser.add_argument("--deployment", choices=("close", "approach"), default="close")
    parser.add_argument("--variants-per-family", type=int, choices=range(1, 9), default=1)
    parser.add_argument("--joint-approach-seed", type=int, help="Add a second seeded suite of distant deployments")
    parser.add_argument("--joint-approach-variants", type=int, choices=range(1, 9), default=1)
    parser.add_argument("--include-known", action="store_true", help="Include the original six maps with the seeded maps")
    parser.add_argument("--verify-families", action="store_true", help="Check the independent family acceptance criterion")
    parser.add_argument("--opening-gate", action="store_true", help="Choose the controller once from opening weapon reach")
    parser.add_argument("--threads", type=int, choices=range(1, 5), default=4)
    args = parser.parse_args()
    if args.verify_families and (args.arena_seed is None or args.include_known):
        parser.error("--verify-families requires an independent seeded suite")
    if args.arena_family and (args.arena_seed is None or args.include_known or args.verify_families):
        parser.error("--arena-family requires a seeded, one-family benchmark")
    if args.deployment == "approach" and (args.arena_seed is None or args.include_known):
        parser.error("--deployment approach requires a separate seeded suite")
    if args.joint_approach_seed is not None and (args.arena_seed is None or not args.include_known):
        parser.error("--joint-approach-seed requires --arena-seed and --include-known")
    command = [str(args.worker.resolve()), "--benchmark", str(args.model.resolve()), str(args.report.resolve())]
    if args.arena_seed is not None:
        if args.deployment == "approach":
            command[1] = "--benchmark-approach"
        else:
            command[1] = "--benchmark-mixed" if args.include_known else "--benchmark-extra"
        command.extend((str(args.arena_seed), str(args.variants_per_family)))
        if args.joint_approach_seed is not None:
            command[1] = "--benchmark-joint"
            command.extend((str(args.joint_approach_seed), str(args.joint_approach_variants)))
        if args.arena_family:
            command[1] = "--benchmark-family"
            command.extend((args.arena_family, args.deployment))
    elif args.include_known:
        parser.error("--include-known requires --arena-seed")
    if args.opening_gate:
        command.append("--opening-gate")
    subprocess.run(
        command,
        check=True,
        env={**os.environ, "RTS_ML_THREADS": str(args.threads)},
    )
    with args.report.open(newline="", encoding="utf-8") as stream:
        rows = list(csv.DictReader(stream))
    score = summarize(rows)
    if score["wins"] + score["draws"] + score["losses"] != 2 * args.expected_arenas:
        raise ValueError("Benchmark produced an unexpected number of arena pairs")
    if args.arena_family:
        prefix = "approach" if args.deployment == "approach" else "generated"
        expected = {
            ("HOLDOUT", f"{prefix}_{args.arena_family}_{args.arena_seed}_{variant:02d}")
            for variant in range(args.variants_per_family)
        }
        if {(row["split"], row["arena"]) for row in rows} != expected:
            raise ValueError("Benchmark produced unexpected arenas for the selected family")
    if args.verify_families:
        score.update(verify_families(rows, args.arena_seed, args.variants_per_family, args.deployment))
    print(json.dumps(score, allow_nan=False))


if __name__ == "__main__":
    main()
