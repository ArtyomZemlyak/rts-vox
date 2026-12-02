#!/usr/bin/env python3
"""Learn plan priorities from contact forecasts or complete finish trials."""

import argparse
import csv
import json
from collections import defaultdict
from pathlib import Path
from statistics import mean

from train_approach_value import group_of, load_trials, pick, SCALE, SHORT_MARGIN


def fit(states):
    totals = defaultdict(float)
    mass = defaultdict(float)
    for plans in states:
        reference = plans["base"][0][-1]
        for name, row in plans.items():
            if name in {"base", "stop-opening"}:
                continue
            influence = 1 / (len(plans) - 1)
            target = max(-1, min(1, (row[0][-1] - reference) / 400))
            totals[name] += target * influence
            mass[name] += influence
    return {name: round(SCALE * total / (mass[name] + 1.5)) for name, total in totals.items()}


def fit_finish(paths, *, reward_gains=False):
    episodes = defaultdict(dict)
    fields = ("arena", "side", "early_plan", "early_tick", "finish_tick")
    for path in paths:
        with path.open(newline="", encoding="utf-8") as handle:
            for row in csv.DictReader(handle, delimiter="\t"):
                key = tuple(row[name] for name in fields)
                plan = row["plan"]
                win, shared = int(row["win"]), int(row["shared"])
                if key[1] not in {"Allied", "Enemy"} or win not in {-1, 0, 1} or shared not in {0, 1}:
                    raise ValueError(f"Invalid finish trial for {key}/{plan}")
                arms = episodes[key]
                if plan in arms:
                    previous_win, previous_shared = arms[plan]
                    if previous_win != win:
                        raise ValueError(f"Conflicting finish outcomes for {key}/{plan}")
                    shared = min(previous_shared, shared)
                arms[plan] = win, shared

    reward, mass = defaultdict(float), defaultdict(float)
    unique_rollouts = 0
    successful = 0
    improved = 0
    for key, arms in episodes.items():
        if "base" not in arms or arms["base"][0] > 0:
            raise ValueError(f"Expected a non-winning baseline for {key}")
        base = arms["base"][0]
        successful += any(win > 0 for win, _ in arms.values())
        improved += any(win > base for win, _ in arms.values())
        independently_scored = [name for name, (_, shared) in arms.items() if name != "base" and not shared]
        unique_rollouts += len(independently_scored)
        for name in independently_scored:
            influence = 1 / len(independently_scored)
            win = arms[name][0]
            gain = max(0.0, (win - base) / 2) if reward_gains else float(win > 0)
            reward[name] += influence * gain
            mass[name] += influence
    if not mass:
        raise ValueError("Finish trials must include at least one independently evaluated alternative")
    names = {name for arms in episodes.values() for name in arms if name != "base"}
    weights = {name: round(SCALE * reward[name] / (mass[name] + 1.5)) for name in names}
    return weights, {"states": len(episodes), "independent_alternatives": unique_rollouts,
                     "states_with_winning_alternative": successful,
                     **({"states_with_outcome_improvement": improved} if reward_gains else {})}


def shortlist(plans, weights, limit, expand_below):
    if "stop-opening" not in plans or plans["base"][0][-1] <= expand_below:
        return plans
    ranked = sorted((name for name in plans if name in weights), key=weights.__getitem__, reverse=True)
    rejected = set(ranked[limit:])
    return {name: row for name, row in plans.items() if name not in rejected}


def physical_pick(plans):
    return pick(plans, lambda row, base: row[0][-1] - base[0][-1], SHORT_MARGIN)


def write_weights(path, weights):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(f"{name}={value}\n" for name, value in sorted(weights.items())), encoding="ascii")


def evaluate(cases, selected):
    points = {key: cases[key][plan][3] for key, plan in selected.items()}
    families = sorted({group_of(key, "family") for key in points})
    return {
        "points": mean(points.values()),
        "family_points": {family: mean(score for key, score in points.items() if group_of(key, "family") == family)
                          for family in families},
        "selected": {"/".join(key): [plan, int(2 * points[key] - 1), cases[key][plan][4]]
                     for key, plan in selected.items()},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--weights", type=Path, required=True)
    parser.add_argument("--folds", type=Path)
    target = parser.add_mutually_exclusive_group()
    target.add_argument("--finish-wins", action="store_true", help="fit priorities for stopping at a confirmed win")
    target.add_argument("--finish-gains", action="store_true", help="fit priorities from positive changes in match points")
    parser.add_argument("--limit", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--expand-below", type=int, default=-120)
    parser.add_argument("trials", nargs="+", type=Path)
    args = parser.parse_args()
    if args.finish_wins or args.finish_gains:
        weights, report = fit_finish(args.trials, reward_gains=args.finish_gains)
        write_weights(args.weights, weights)
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        successful = "states_with_outcome_improvement" if args.finish_gains else "states_with_winning_alternative"
        print("finish", report["states"], report["independent_alternatives"], report[successful])
        return
    pool = load_trials(args.trials)
    weights = fit(pool.values())
    if not weights:
        parser.error("The trials must include at least one alternative")
    write_weights(args.weights, weights)
    report = {"states": len(pool), "limit": args.limit, "expand_below": args.expand_below, "result": {}}
    for deployment in ("generated", "approach"):
        cases = {key: plans for key, plans in pool.items() if key[0].startswith(deployment + "_")}
        if not cases:
            continue
        baseline = evaluate(cases, {key: physical_pick(plans) for key, plans in cases.items()})
        for split in ("seed", "family"):
            groups = sorted({group_of(key, split) for key in cases})
            if len(groups) < 2:
                continue
            predicted = {}
            pruned = 0
            for held in groups:
                fold = fit(plans for key, plans in pool.items() if group_of(key, split) != held)
                if args.folds:
                    write_weights(args.folds / f"priority-{split}-{held}.txt", fold)
                for key, plans in cases.items():
                    if group_of(key, split) != held:
                        continue
                    kept = shortlist(plans, fold, args.limit, args.expand_below)
                    pruned += len(plans) - len(kept)
                    predicted[key] = physical_pick(kept)
            measured = evaluate(cases, predicted)
            report["result"][f"{deployment}/{split}"] = {"full": baseline, "priority": measured, "pruned": pruned}
            print(deployment, split, "full", baseline["points"], "priority", measured["points"], "pruned", pruned)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
