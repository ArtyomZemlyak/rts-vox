#!/usr/bin/env python3
"""Learn whether additional RTS forecast ticks would change an accepted order."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
from statistics import mean

import numpy as np

import calibrate_contact_forecast as calibration


contact = calibration.contact
HORIZONS = (180, 220, 260)
POLICIES = ("current", "small-180", "active-180", "learned")
BASE = contact.phase.BASE


def extra_checkpoints(indices, use_exchange):
    rows = {}
    for path in indices:
        index = json.loads(path.read_bytes())
        if tuple(index["middle"]) != HORIZONS:
            raise ValueError(f"{path} needs {HORIZONS} intermediate forecasts")
        for case in index["cases"]:
            key = tuple(case[name] for name in ("family", "seed", "deployment", "opponent"))
            with (path.parent / case["table"]).open(newline="", encoding="utf-8") as file:
                for row in csv.DictReader(file, delimiter="\t"):
                    state = rows.setdefault((*key, row["side"]), {})
                    action = tuple(json.loads(row["action"]))
                    middle = json.loads(row["forecast_middle"])
                    exchange = json.loads(row["exchange"])[:3] if use_exchange else []
                    if action in state or len(middle) != len(HORIZONS) or any(len(point) != 8 for point in middle):
                        raise ValueError(f"Malformed intermediate trajectory in {path}")
                    if use_exchange and (len(exchange) != 3 or any(len(point) != 12 for point in exchange)):
                        raise ValueError(f"Malformed short exchange observations in {path}")
                    state[action] = middle, exchange
    return rows


def exchange_features(points):
    scales = [4, 4, 80, 80, 8, 8, 8, 8, 1024, 1024, 8, 8]
    if not points:
        return np.empty(0)
    return np.minimum(1, np.array(points) / scales).flatten()


def make_dataset(states, traces, extended, middle, weights):
    rows = []
    for state in states:
        key = contact.cascade.state_key(state)
        short = traces[key]
        extra = middle[key]
        if extra.keys() != short.keys():
            raise ValueError(f"Intermediate trajectories disagree with the short forecast in {key}")
        orders = contact.cascade.ml_rank(state.options, weights)
        current = contact.select_action(orders, short, extended.get(key))
        pick = contact.trajectory.heuristic_choice(orders, short)
        gain = state.options[current][1] if current else 0
        point = (state.baseline + 1) / 2 + gain
        data = dict(state=state, current=point, candidate=np.full(len(HORIZONS), point),
                    ticks=np.zeros(len(HORIZONS), dtype=int), small=False, features=None)
        if pick is not None and min(short[pick][-1][3:5]) > 0:
            combatants = [BASE, *orders]
            active = sum(min(short[action][-1][3:5]) > 0 for action in combatants)
            for index, horizon in enumerate(HORIZONS):
                samples = {action: [extra[action][0][index]] for action in combatants}
                chosen = contact.trajectory.heuristic_choice(orders, samples)
                data["candidate"][index] = (state.baseline + 1) / 2 + (state.options[chosen][1] if chosen else 0)
                data["ticks"][index] = active * (horizon - 160)
            baseline = calibration.features(short[BASE])
            exchange = exchange_features(extra[BASE][1])
            data["features"] = np.concatenate((baseline, calibration.features(short[pick]) - baseline,
                                              exchange, exchange_features(extra[pick][1]) - exchange))
            data["small"] = sum(short[pick][-1][3:5]) <= 3
        rows.append(data)
    return rows


def fit(rows, folds, cost, benchmark_cuda):
    selected = [index for index, row in enumerate(rows) if row["features"] is not None]
    if not selected:
        raise ValueError("No advances to an intermediate horizon are applicable")
    features = np.stack([rows[index]["features"] for index in selected])
    target = np.stack([rows[index]["candidate"] - rows[index]["current"]
                       - cost * rows[index]["ticks"] / 480 for index in selected])
    mass = np.stack([mask[selected] for mask in folds.values()]).astype(float)
    penalty = np.eye(features.shape[1]) * 2
    banks, timing = contact.shortlist.fit([(features, mass, values, penalty) for values in target.T], benchmark_cuda)
    return np.array(banks).transpose(1, 0, 2), dict(timing, eligible=len(selected))


def evaluate(rows, folds, bank):
    result = {name: {} for name in POLICIES}
    for (fold, mask), weights in zip(folds.items(), bank, strict=True):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        for row, used in zip(rows, mask, strict=True):
            if used:
                continue
            x = row["features"]
            state = row["state"]
            estimate = weights @ x / contact.phase.WEIGHT_SCALE if x is not None else np.zeros(len(HORIZONS))
            advance = int(np.argmax(estimate)) if estimate.max() > 0 else None
            choices = (None, 0 if row["small"] else None, 0 if x is not None else None, advance)
            for name, choice in zip(POLICIES, choices, strict=True):
                result[name].setdefault(split, []).append(dict(
                    held_out=label, family=state.family, seed=state.seed, deployment=state.deployment,
                    opponent=state.opponent, side=state.side, current=row["current"],
                    points=row["current"] if choice is None else float(row["candidate"][choice]),
                    extra_requested_ticks=0 if choice is None else int(row["ticks"][choice]),
                    horizon=HORIZONS[choice] if choice is not None else None))
    return result


def summarize(samples):
    return dict(points=mean(row["points"] for row in samples),
                gains=sum(row["points"] > row["current"] for row in samples),
                losses=sum(row["points"] < row["current"] for row in samples),
                advanced=sum(row["horizon"] is not None for row in samples),
                extra_requested_ticks=sum(row["extra_requested_ticks"] for row in samples))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--exchange", action="store_true")
    parser.add_argument("--cost", type=float, default=.05, help="match point cost per 480 requested extra ticks")
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    if not np.isfinite(args.cost) or args.cost < 0:
        parser.error("--cost must be finite and nonnegative")
    states, traces, long = contact.read_states(args.indices, True)
    rates = extra_checkpoints(args.indices, args.exchange)
    prior = list(map(int, args.prior.read_text(encoding="ascii").strip().split(",")))
    if len(prior) != contact.interactions.WIDTH:
        raise ValueError("Expected the frozen 90-coefficient shortlist")
    rows = make_dataset(states, traces, long, rates, prior)
    folds = contact.trajectory.fitting_folds(states)
    groups = np.array([state.seed % 4 for state in states])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    bank, timing = fit(rows, folds, args.cost, args.benchmark_cuda)
    predictions = evaluate(rows, folds, bank)
    report = dict(states=len(states), timing=timing, cost=args.cost, exchange=args.exchange, horizons=HORIZONS,
                  weights=bank[0].tolist(),
                  digests={str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in [args.prior, *args.indices]},
                  models={name: {fold: summarize(values) for fold, values in groups.items()}
                          for name, groups in predictions.items()})
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps({name: row.get("seed-group") for name, row in report["models"].items()}), flush=True)


if __name__ == "__main__":
    main()
