"""Learn one replacement in a strong, fixed three-order RTS forecast."""

import json
import os
import sys
from dataclasses import dataclass
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
audit = import_module("score-contact-decision-gaps-v1")
paired = audit.contact
forecast = paired.forecast
SCALE, WIDTH = forecast.phase.FEATURE_SCALE, forecast.interactions.WIDTH
KINDS = (0, 1, 2, 4)
ASSETS = {**audit.ASSETS, "scorer": Path(__file__).resolve(), "audit": Path(audit.__file__).resolve(),
          "shared": Path(paired.__file__).resolve(),
          "sight": audit.LAB / "runs/rts-vox-contact-forecast-sight-labels-v1/nodes/node_0/forecast-sight-labels-index.json"}


@dataclass(frozen=True)
class Battle:
    cohort: str
    family: str
    seed: int
    deployment: str
    opponent: str
    side: str
    ordinary: dict
    pairs: tuple
    points: dict
    short: dict
    long: dict


def paired_battles(path, cohort):
    index = json.loads(path.read_bytes())
    if index["checkpoints"] != paired.CHECKPOINTS or index["decision_stage"] != "first-sight":
        raise ValueError(f"Unexpected first-contact protocol in {path}")
    battles = []
    for case in index["cases"]:
        for side, orders in paired.read_table(path.parent / case["table"], case).items():
            ordinary = {action: (order.features,) for action, order in orders.items() if action[0] in range(3)}
            pairs = tuple(sorted(action for action in orders if action[0] == 4))
            points = {action: (order.outcome + 1) / 2 for action, order in orders.items()}
            short = {action: order.trajectory[:3] for action, order in orders.items()}
            long = {action: order.trajectory[3:4] for action, order in orders.items()}
            battles.append(Battle(cohort, *paired.case_key(case), side, ordinary, pairs, points, short, long))
    if len(battles) != index["states"]:
        raise ValueError(f"Incomplete paired corpus {path}")
    return battles


def read_battles():
    held = paired_battles(ASSETS["difficult"], "difficult")
    training = paired_battles(ASSETS["ordinary"], "ordinary")
    held_seeds = {row.seed for row in held}
    path = ASSETS["sight"]
    if json.loads(path.read_bytes())["decision_stage"] != "first-sight":
        raise ValueError("The historic sight cohort must use the early decision")
    historical, traces, extended = forecast.read_states([path], True)
    for state in historical:
        identity = forecast.cascade.state_key(state)
        if state.seed in held_seeds:
            continue
        base = (state.baseline + 1) / 2
        points = {paired.BASE: base, **{key: base + data[1] for key, data in state.options.items()}}
        training.append(Battle("sight", *identity, state.options, (), points, traces[identity], extended[identity]))
    identities = [forecast.cascade.state_key(row) for row in (*training, *held)]
    if len(identities) != len(set(identities)) or {row.seed for row in training} & held_seeds:
        raise ValueError("Repeated or overlapping map starts across the swap study")
    return training, held


def make_example(battle, prior):
    fixed = forecast.cascade.fixed_rank(battle.ordinary, paired.SHORTLIST)
    learned = forecast.cascade.ml_rank(battle.ordinary, prior, paired.SHORTLIST)

    def replay(slate):
        chosen = forecast.select_action(slate, battle.short, battle.long) or paired.BASE
        return chosen, battle.points[chosen]

    def inputs(action):
        kind, first, second = action
        if kind == 4:
            return forecast.shortlist.pair_features(battle.ordinary[1, 0, first][0],
                                                    battle.ordinary[1, 0, second][0])
        return battle.ordinary[action][0] + [0] * WIDTH

    alternatives = {}
    if len(fixed) == paired.SHORTLIST:
        outside = sorted(set(battle.ordinary).union(battle.pairs).difference(fixed))
        for index, old in enumerate(fixed):
            previous = battle.ordinary[old][0]
            remaining = [item for item in fixed if item != old]
            for action in outside:
                encoded = inputs(action)
                diff = [left - right for left, right in zip(encoded[:WIDTH], previous, strict=True)]
                flags = [SCALE, *(SCALE * (action[0] == kind) for kind in KINDS),
                         *(SCALE * (old[0] == kind) for kind in KINDS),
                         *(SCALE * (index == position) for position in range(paired.SHORTLIST)),
                         SCALE * sum(item[0] == action[0] for item in remaining)]
                alternatives[index, action] = ([*flags, *diff, *encoded[WIDTH:]], replay([*remaining, action]))
    return dict(battle=battle, fixed=fixed, standard=replay(fixed), ordinary=replay(learned), alternatives=alternatives)


def ridge(examples, folds):
    positions, vectors, gains, masses = [], [], [], []
    for i, row in enumerate(examples):
        for features, outcome in row["alternatives"].values():
            positions.append(i)
            vectors.append(features)
            gains.append(outcome[1] - row["standard"][1])
            masses.append(1 / len(row["alternatives"]))
    if not positions:
        raise ValueError("The training starts offer no replacements for the fixed shortlist")
    positions = np.asarray(positions)
    x = np.asarray(vectors) / SCALE
    weights = np.stack([mask[positions] * masses for mask in folds.values()])
    penalty = np.diag([4] * (x.shape[1] - 2 * WIDTH) + [16] * (2 * WIDTH))
    (bank,), timing = forecast.shortlist.fit([(x, weights, np.asarray(gains), penalty)], True)
    return bank, dict(timing, examples=len(gains), examples_changing_outcome=int(np.count_nonzero(gains)))


def score(example, ridge_weights, expected_weights):
    battle = example["battle"]
    baseline = example["standard"][1]
    alternatives = example["alternatives"]
    models = {}
    for name, weights in (("ridge-swap", ridge_weights), ("expected-swap", expected_weights)):
        scores = {key: sum(a * b for a, b in zip(vector, weights, strict=True))
                  for key, (vector, _) in alternatives.items()}
        key = min((key for key, score in scores.items() if score > 0),
                  key=lambda key: (-scores[key], key), default=None)
        picked = alternatives[key][1] if key is not None else example["standard"]
        models[name] = dict(swap=key, action=picked[0], points=picked[1])
    return dict(family=battle.family, seed=battle.seed, deployment=battle.deployment, opponent=battle.opponent,
                side=battle.side, policies={"fixed-three": baseline, "ordinary-three": example["ordinary"][1],
                                           **{name: data["points"] for name, data in models.items()}},
                models=models, oracle=max([baseline, *(result[1] for _, result in alternatives.values())]))


def summarize(results):
    return dict(games=len(results), seeds=len({row["seed"] for row in results}),
                oracle=mean(row["oracle"] for row in results),
                policies={name: dict(points=mean(row["policies"][name] for row in results),
                                     gains=sum(row["policies"][name] > row["policies"]["fixed-three"] for row in results),
                                     losses=sum(row["policies"][name] < row["policies"]["fixed-three"] for row in results))
                          for name in results[0]["policies"]})


def with_strata(results):
    groups = {}
    for field in ("family", "deployment", "opponent"):
        groups[field] = {label: summarize([row for row in results if row[field] == label])
                         for label in sorted({row[field] for row in results})}
    return dict(**summarize(results), strata=groups)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Fixed swap assets differ from the frozen request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    training, held = read_battles()
    rows = [make_example(row, prior) for row in training]
    folds = forecast.trajectory.fitting_folds(training)
    groups = np.asarray([row.seed % 4 for row in training])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    a, timing_a = ridge(rows, folds)
    b, timing_b = paired.fit_expected(rows, folds, True)
    results = {}
    for (fold, mask), left, right in zip(folds.items(), a, b, strict=True):
        split, _, label = fold.partition("/")
        if label:
            results.setdefault(split, []).extend(score(row, left, right) for row, seen in zip(rows, mask, strict=True) if not seen)
    results["difficult"] = [score(make_example(row, prior), a[0], b[0]) for row in held]
    reports = {split: with_strata(scored) for split, scored in results.items()}
    result = dict(assets=frozen, training=len(training), difficult=len(held), reports=reports,
                  weights={"ridge-swap": a[0], "expected-swap": b[0]}, timing={"ridge": timing_a, "expected": timing_b},
                  predictions=results)
    Path("contact-fixed-swap-index.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"fixed_swap_points": reports["seed-group"]["policies"]["expected-swap"]["points"],
                      "reports": {split: entry["policies"] for split, entry in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
