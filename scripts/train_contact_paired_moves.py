#!/usr/bin/env python3
"""Learn when a coordinated move should replace the last RTS forecast candidate."""

import argparse
import csv
import hashlib
import json
from collections import defaultdict
from dataclasses import dataclass
from math import isfinite
from pathlib import Path
from statistics import mean

import numpy as np

import train_contact_expected_pair as forecast


BASE = forecast.phase.BASE
SHORTLIST = 3
CHECKPOINTS = [40, 80, 160, 320, "terminal"]
WIDTH = 2 * forecast.interactions.WIDTH + 1
POLICIES = ("fixed-three", "ordinary-three", "fixed-pair-slot", "learned-pair-slot")


@dataclass(frozen=True)
class Order:
    features: list
    outcome: int
    trajectory: list


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read_table(path, case):
    if digest(path) != case["sha256"]:
        raise ValueError(f"Paired move table digest mismatch in {path}")
    prefix = "approach" if case["deployment"] == "approach" else "generated"
    arena = f"{prefix}_{case['family']}_{case['seed']}_00"
    sides = {"Allied": {}, "Enemy": {}}
    ticks = defaultdict(set)
    with path.open(newline="", encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            side = row["side"]
            action = tuple(json.loads(row["action"]))
            if (row["arena"] != arena or side not in sides or len(action) != 3
                    or any(type(value) is not int or value < 0 for value in action)
                    or (action[0] == 3 and action != BASE) or action[0] > 4 or action in sides[side]):
                raise ValueError(f"Invalid or repeated paired move row in {path}")
            static = json.loads(row["features"])
            context = json.loads(row["context"])
            if (len(static) != forecast.phase.FEATURE_COUNT
                    or len(static) + len(context) != forecast.phase.CONTEXT_FEATURE_COUNT
                    or any(type(value) is not int or abs(value) > forecast.phase.FEATURE_SCALE
                           for value in (*static, *context))):
                raise ValueError(f"Bad paired move features in {path}/{side}/{action}")
            trajectory = json.loads(row["trajectory"])
            outcome = int(row["win"])
            if (len(trajectory) != len(CHECKPOINTS) or any(len(point) != 8 or not all(map(isfinite, point))
                                                       for point in trajectory)
                    or outcome not in (-1, 0, 1) or trajectory[-1][0] != outcome
                    or trajectory[-1][-1] != float(row["score"])):
                raise ValueError(f"Bad paired move trajectory in {path}/{side}/{action}")
            ticks[side].add(int(row["tick"]))
            sides[side][action] = Order(forecast.interactions.expand(static + context), outcome, trajectory)
    for side, orders in sides.items():
        if BASE not in orders or len(ticks[side]) != 1 or (len(orders) > 1 and min(ticks[side]) < 0):
            raise ValueError(f"Bad first-sight deadline in {path}/{side}")
        for action in orders:
            kind, left, right = action
            if kind == 4 and (left >= right or (1, 0, left) not in orders or (1, 0, right) not in orders):
                raise ValueError(f"Missing individual route for {path}/{side}/{action}")
    return sides


def features_for_pair(action, orders, incumbent):
    _, first, second = action
    left = orders[1, 0, first].features
    right = orders[1, 0, second].features
    combined = forecast.shortlist.pair_features(left, right)
    size = forecast.interactions.WIDTH
    rival = orders[incumbent].features if incumbent is not None else [0] * size
    differences = [value - other for value, other in zip(combined[:size], rival, strict=True)]
    return [forecast.phase.FEATURE_SCALE, *differences, *combined[size:]]


def examples(case, cohort, side, orders, prior):
    base = orders[BASE].outcome
    ordinary = {action: (order.features,) for action, order in orders.items() if action[0] in range(3)}
    state = forecast.phase.State(cohort, case["family"], case["seed"], case["deployment"], case["opponent"], side, base, ordinary)
    short = {action: order.trajectory[:3] for action, order in orders.items()}
    long = {action: order.trajectory[3:4] for action, order in orders.items()}

    def replay(shortlist):
        picked = forecast.select_action(shortlist, short, long)
        return picked, (orders[picked or BASE].outcome + 1) / 2

    fixed = replay(forecast.cascade.fixed_rank(ordinary, SHORTLIST))
    ranked = forecast.cascade.ml_rank(ordinary, prior, SHORTLIST)
    standard = replay(ranked)
    prefix = ranked[:SHORTLIST - 1]
    incumbent = ranked[-1] if len(ranked) == SHORTLIST else None
    alternatives = {action: (features_for_pair(action, orders, incumbent), replay([*prefix, action]))
                    for action in orders if action[0] == 4}
    oracle = (max(order.outcome for order in orders.values()) + 1) / 2
    return dict(state=state, fixed=fixed, standard=standard, alternatives=alternatives, oracle=oracle)


def load(indices, prior):
    battles = []
    seen = set()
    for path in indices:
        index = json.loads(path.read_bytes())
        if index["checkpoints"] != CHECKPOINTS or index["decision_stage"] != "first-sight":
            raise ValueError(f"Unexpected first-sight checkpoints in {path}")
        if len(index["cases"]) * 2 != index["states"]:
            raise ValueError(f"Incomplete paired move index {path}")
        for case in index["cases"]:
            for side, orders in read_table(path.parent / case["table"], case).items():
                row = examples(case, index["cohort"], side, orders, prior)
                key = forecast.cascade.state_key(row["state"])
                if key in seen:
                    raise ValueError(f"Duplicate paired move situation {key}")
                seen.add(key)
                battles.append(row)
    return battles


def fit(battles, folds, benchmark_cuda):
    rows = [(index, features, points - row["standard"][1], 1 / len(row["alternatives"]))
            for index, row in enumerate(battles) for features, (_, points) in row["alternatives"].values()]
    if not rows:
        raise ValueError("Training needs accepted paired routes")
    positions = np.asarray([row[0] for row in rows])
    x = np.asarray([row[1] for row in rows]) / forecast.phase.FEATURE_SCALE
    target = np.asarray([row[2] for row in rows])
    mass = np.asarray([row[3] for row in rows])
    weights = np.stack([mask[positions] * mass for mask in folds.values()])
    penalty = np.diag([1.5] + [4.0] * (WIDTH - 1))
    (bank,), timing = forecast.shortlist.fit([(x, weights, target, penalty)], benchmark_cuda)
    return bank, dict(timing, examples=len(rows), examples_changing_outcome=int(np.count_nonzero(target)))


def policies(row, weights):
    alternatives = row["alternatives"]
    fixed = min(alternatives, key=lambda action: (action[1] + action[2], action), default=None)
    scores = {action: sum(value * coef for value, coef in zip(features, weights, strict=True))
              for action, (features, _) in alternatives.items()}
    learned = min((action for action in scores if scores[action] > 0), key=lambda action: (-scores[action], action), default=None)
    fixed_choice = alternatives[fixed][1] if fixed is not None else row["standard"]
    learned_choice = alternatives[learned][1] if learned is not None else row["standard"]
    return (row["fixed"], row["standard"], fixed_choice, learned_choice), (None, None, fixed, learned)


def evaluate(battles, folds, bank):
    predictions = defaultdict(list)
    for (fold, mask), weights in zip(folds.items(), bank, strict=True):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        for row, seen in zip(battles, mask, strict=True):
            if seen:
                continue
            state = row["state"]
            decisions, proposed = policies(row, weights)
            predictions[split].append(dict(held_out=label, family=state.family, seed=state.seed,
                deployment=state.deployment, opponent=state.opponent, side=state.side,
                oracle=row["oracle"], slot_oracle=max([row["standard"][1], *(choice[1][1] for choice in row["alternatives"].values())]),
                policies={name: dict(action=action, points=points, pair_slot=pair)
                          for name, (action, points), pair in zip(POLICIES, decisions, proposed, strict=True)}))
    return dict(predictions)


def summarize(rows):
    return dict(states=len(rows), oracle=mean(row["oracle"] for row in rows), slot_oracle=mean(row["slot_oracle"] for row in rows),
                policies={name: dict(points=mean(row["policies"][name]["points"] for row in rows),
                                     tried_pairs=sum(row["policies"][name]["pair_slot"] is not None for row in rows),
                                     applied_pairs=sum((row["policies"][name]["action"] or BASE)[0] == 4 for row in rows),
                                     gains=sum(row["policies"][name]["points"] > row["policies"]["ordinary-three"]["points"] for row in rows),
                                     losses=sum(row["policies"][name]["points"] < row["policies"]["ordinary-three"]["points"] for row in rows))
                          for name in POLICIES})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--holdout", type=Path, action="append", default=[])
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    prior = list(map(int, args.prior.read_text(encoding="ascii").strip().split(",")))
    if len(prior) != forecast.interactions.WIDTH:
        raise ValueError("Expected the native shared shortlist weights")
    battles = load(args.indices, prior)
    states = [row["state"] for row in battles]
    folds = forecast.trajectory.fitting_folds(states)
    groups = np.array([state.seed % 4 for state in states])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    bank, timing = fit(battles, folds, args.benchmark_cuda)
    predictions = evaluate(battles, folds, bank)
    if args.holdout:
        held = load(args.holdout, prior)
        if {state.seed for state in states} & {row["state"].seed for row in held}:
            raise ValueError("Training and holdout map seeds overlap")
        masks = {"holdout/all": np.zeros(len(held), dtype=bool)}
        predictions.update(evaluate(held, masks, bank[:1]))
    models = {split: dict(**summarize(rows), strata={
        field: {name: summarize([row for row in rows if row[field] == name]) for name in sorted({row[field] for row in rows})}
        for field in ("family", "deployment", "opponent")}) for split, rows in predictions.items()}
    args.out.mkdir(parents=True, exist_ok=True)
    coefficients = bank[0]
    if max(map(abs, coefficients)) > 1_000_000:
        raise ValueError("Pair coefficients exceed native bounds")
    weights = args.out / "paired-slot.txt"
    weights.write_text(",".join(map(str, coefficients)), encoding="ascii")
    report = dict(states=len(states), timing=timing, coefficients=coefficients, models=models,
                  digests={str(path): digest(path) for path in (args.prior, *args.indices, *args.holdout, weights)})
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2) + "\n", encoding="utf-8")
    print(json.dumps({split: row["policies"] for split, row in models.items()}), flush=True)
    print(json.dumps(timing), flush=True)


if __name__ == "__main__":
    main()
