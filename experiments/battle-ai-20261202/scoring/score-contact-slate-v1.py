"""Learn complementary sets of three forecast orders from exact RTS replays."""

import json
import os
import sys
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
swap = import_module("score-contact-fixed-swap-v1")
forecast, paired = swap.forecast, swap.paired
ASSETS = {**swap.ASSETS, "scorer": Path(__file__).resolve(), "proposal": Path(swap.__file__).resolve()}
LIMIT, LEADER_COUNT = 3, 4
MODELS = ("ridge-slate", "expected-slate")


def build_example(battle, prior):
    fixed = forecast.cascade.fixed_rank(battle.ordinary, LEADER_COUNT)
    ordinary = forecast.cascade.ml_rank(battle.ordinary, prior, LEADER_COUNT)
    leader = tuple(sorted(ordinary[:LIMIT]))

    def replay(orders):
        chosen = forecast.select_action(orders, battle.short, battle.long) or paired.BASE
        return chosen, battle.points[chosen]

    baseline = replay(leader)
    alternatives = {}
    if len(leader) < LIMIT:
        return dict(battle=battle, fixed=replay(fixed[:LIMIT]), standard=baseline, alternatives=alternatives)

    ordinary_inputs = {action: features[0] for action, features in battle.ordinary.items()}
    pool = set(fixed) | set(ordinary)
    if battle.pairs:
        inputs = {action: forecast.shortlist.pair_features(ordinary_inputs[1, 0, action[1]],
                                                          ordinary_inputs[1, 0, action[2]])[:swap.WIDTH]
                  for action in battle.pairs}
        cheapest_pair = min(battle.pairs, key=lambda action: (sum(action[1:]), action))
        highest_pair = min(battle.pairs, key=lambda action: (-sum(a * b for a, b in zip(inputs[action], prior, strict=True)), action))
        pool.update((cheapest_pair, highest_pair))
        ordinary_inputs.update({action: inputs[action] for action in pool if action[0] == 4})

    def aggregate(orders):
        vectors = [ordinary_inputs[action] for action in orders]
        columns = list(zip(*vectors, strict=True))
        return ([sum(values) for values in columns],
                [max(values) - min(values) for values in columns],
                [sum(action[0] == kind for action in orders) for kind in swap.KINDS])

    reference, reference_ranges, reference_kinds = aggregate(leader)
    for slate in combinations(sorted(pool), LIMIT):
        if slate == leader:
            continue
        values, ranges, kinds = aggregate(slate)
        flags = [swap.SCALE, *(swap.SCALE * (count - old) for count, old in zip(kinds, reference_kinds, strict=True)),
                 swap.SCALE * len(set(slate).intersection(fixed[:LIMIT]))]
        shifts = [new - old for new, old in zip(values, reference, strict=True)]
        spread = [new - old for new, old in zip(ranges, reference_ranges, strict=True)]
        alternatives[slate] = ([*flags, *shifts, *spread], replay(slate))
    return dict(battle=battle, fixed=replay(fixed[:LIMIT]), standard=baseline, alternatives=alternatives)


def score(example, weights):
    battle = example["battle"]
    baseline = example["standard"][1]
    alternatives = example["alternatives"]
    verdicts = {}
    for name, coefficients in zip(MODELS, weights, strict=True):
        def rank(slate):
            return -sum(a * b for a, b in zip(alternatives[slate][0], coefficients, strict=True)), slate
        choice = min(alternatives, key=rank, default=None)
        changed = choice is not None and rank(choice)[0] < 0
        verdicts[name] = dict(points=alternatives[choice][1][1] if changed else baseline, changed=changed)
    return dict(family=battle.family, seed=battle.seed, deployment=battle.deployment, opponent=battle.opponent,
                side=battle.side, policies={"fixed-three": example["fixed"][1], "ordinary-three": baseline,
                                           **{name: data["points"] for name, data in verdicts.items()}},
                changed={name: data["changed"] for name, data in verdicts.items()},
                oracle=max([baseline, *(result[1] for _, result in alternatives.values())]))


def summarize(results):
    result = swap.with_strata(results)
    for name, values in result["policies"].items():
        values["wins_over_ordinary"] = sum(row["policies"][name] > row["policies"]["ordinary-three"] for row in results)
        values["losses_to_ordinary"] = sum(row["policies"][name] < row["policies"]["ordinary-three"] for row in results)
        if name in MODELS:
            values["changed_slates"] = sum(row["changed"][name] for row in results)
    result["both_controls_oracle"] = mean(max(row["policies"]["fixed-three"], row["policies"]["ordinary-three"])
                                          for row in results)
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Slate learning assets differ from the frozen request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    training, held = swap.read_battles()
    rows = [build_example(row, prior) for row in training]
    folds = forecast.trajectory.fitting_folds(training)
    groups = np.asarray([row.seed % 4 for row in training])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    a, timing_a = swap.ridge(rows, folds)
    b, timing_b = paired.fit_expected(rows, folds, True)
    results = {}
    for (fold, mask), left, right in zip(folds.items(), a, b, strict=True):
        split, _, label = fold.partition("/")
        if label:
            results.setdefault(split, []).extend(score(row, (left, right)) for row, seen in zip(rows, mask, strict=True) if not seen)
    results["difficult"] = [score(build_example(row, prior), (a[0], b[0])) for row in held]
    reports = {split: summarize(selected) for split, selected in results.items()}
    index = dict(assets=frozen, training=len(training), difficult=len(held), reports=reports,
                 weights=dict(zip(MODELS, (a[0], b[0]), strict=True)), timing={"ridge": timing_a, "expected": timing_b})
    Path("contact-slate-index.json").write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"slate_points": reports["seed-group"]["policies"]["expected-slate"]["points"],
                      "reports": {split: entry["policies"] for split, entry in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
