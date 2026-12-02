"""Fit the third RTS forecast candidate using the first two 160-tick results."""

import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
audit = import_module("score-contact-decision-gaps-v1")
contact = audit.contact
phase = contact.forecast.phase
SCALE = phase.FEATURE_SCALE
ASSETS = {**audit.ASSETS, "trainer": Path(__file__).resolve(), "shared_trainer": Path(contact.__file__)}


def bounded(value, unit):
    return round(max(-1, min(1, value / unit)) * SCALE)


def examples(case, cohort, side, orders, weights):
    options = {action: (order.features,) for action, order in orders.items() if action[0] in range(3)}
    state = phase.State(cohort, case["family"], case["seed"], case["deployment"], case["opponent"],
                        side, orders[contact.BASE].outcome, options)
    ranker = contact.forecast.cascade
    ranked = ranker.ml_rank(state.options, weights, len(state.options))
    prefix = ranked[:2]
    incumbent = ranked[2] if len(ranked) >= 3 else None
    candidates = [*ranked[3:], *(action for action in orders if action[0] == 4)]
    short = {action: order.trajectory[:3] for action, order in orders.items()}
    long = {action: order.trajectory[3:4] for action, order in orders.items()}
    baseline = short[contact.BASE][-1]
    preview = max((short[action][-1][-1] - baseline[-1] for action in prefix), default=0.0)
    declined = contact.forecast.trajectory.heuristic_choice(prefix, short) is None

    def replay(action):
        slate = prefix if action is None else [*prefix, action]
        picked = contact.forecast.select_action(slate, short, long)
        return picked, (orders[picked or contact.BASE].outcome + 1) / 2

    def priority(action):
        return sum(value * coef for value, coef in zip(orders[action].features, weights, strict=True))

    original = replay(incumbent)
    reference = priority(incumbent) if incumbent is not None else 0
    alternatives = {}
    for action in sorted(candidates):
        kind, first, second = action
        own = mean([priority((1, 0, first)), priority((1, 0, second))]) if kind == 4 else priority(action)
        types = [SCALE * (kind == key) for key in audit.KINDS]
        static = [SCALE, *types, bounded(own - reference, SCALE * phase.WEIGHT_SCALE),
                  round(SCALE / (1 + first + second))]
        signals = [bounded(preview, 96), bounded(baseline[-1], 192),
                   SCALE * declined, SCALE * (min(baseline[3:5]) <= 0)]
        contextual = [*static, *signals, *(signal if value else 0 for value in types for signal in signals)]
        alternatives[action] = static, contextual, replay(action)
    return dict(state=state, standard=original, alternatives=alternatives, declined=declined)


def fit(rows, folds, feature_block):
    battles = [dict(standard=row["standard"],
                    alternatives={action: (options[feature_block], options[-1])
                                  for action, options in row["alternatives"].items()}) for row in rows]
    return contact.fit_expected(battles, folds, benchmark_cuda=True)


def evaluate(row, models):
    base = row["standard"][1]
    alternatives = row["alternatives"]
    fixed = min((action for action in alternatives if action[0] == 4),
                key=lambda action: (sum(action[1:]), action), default=None)
    points = {"ordinary_three": base,
              "fixed_pair": base if fixed is None else alternatives[fixed][-1][1],
              "pair_if_prefix_declines": base if fixed is None or not row["declined"] else alternatives[fixed][-1][1]}
    for block, (name, weights) in enumerate(models.items()):
        scores = {action: sum(value * weight for value, weight in zip(options[block], weights, strict=True))
                  for action, options in alternatives.items()}
        chosen = min((action for action in scores if scores[action] > 0),
                     key=lambda action: (-scores[action], action), default=None)
        points[name] = base if chosen is None else alternatives[chosen][-1][1]
    return points


def summarize(results):
    return {name: {"points": mean(row["points"][name] for row in results),
                   "improved": sum(row["points"][name] > row["points"]["ordinary_three"] for row in results),
                   "regressed": sum(row["points"][name] < row["points"]["ordinary_three"] for row in results)}
            for name in results[0]["points"]}


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if {key: contact.digest(path) for key, path in ASSETS.items()} != frozen:
        raise ValueError("Third forecast assets differ from the frozen request")
    weights = tuple(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    rows = []
    for cohort in ("ordinary", "difficult"):
        path = ASSETS[cohort]
        index = json.loads(path.read_bytes())
        if index["decision_stage"] != "first-sight" or index["checkpoints"] != contact.CHECKPOINTS:
            raise ValueError(f"Unexpected forecast protocol in {path}")
        if index["states"] != 2 * len(index["cases"]):
            raise ValueError(f"Incomplete cohort {path}")
        for case in index["cases"]:
            for side, orders in contact.read_table(path.parent / case["table"], case).items():
                rows.append(examples(case, cohort, side, orders, weights))
    states = [row["state"] for row in rows]
    keys = [contact.forecast.cascade.state_key(state) for state in states]
    if len(set(keys)) != len(keys):
        raise ValueError("Repeated scenario in forecast training")
    seeds = np.array([state.seed for state in states])
    groups = seeds % 4
    folds = contact.forecast.trajectory.fitting_folds(states)
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    banks = {}
    timing = {}
    for block, name in enumerate(("static_slot", "prefix_conditioned_slot")):
        banks[name], timing[name] = fit(rows, folds, block)
    by_split = {}
    for i, (fold, training) in enumerate(folds.items()):
        split, _, holdout = fold.partition("/")
        if not holdout:
            continue
        for row, trained in zip(rows, training, strict=True):
            if trained:
                continue
            state = row["state"]
            points = evaluate(row, {name: bank[i] for name, bank in banks.items()})
            selected = by_split.setdefault(split, [])
            selected.append(dict(family=state.family, deployment=state.deployment, opponent=state.opponent,
                                 seed=state.seed, side=state.side, cohort=state.cohort, points=points))
    aggregate = {split: summarize(results) for split, results in by_split.items()}
    result = dict(assets=frozen, timing=timing, summary=aggregate, held_out=by_split)
    Path("contact-third-forecast-index.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"conditioned_points": aggregate["seed-group"]["prefix_conditioned_slot"]["points"],
                      "summary": aggregate, "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
