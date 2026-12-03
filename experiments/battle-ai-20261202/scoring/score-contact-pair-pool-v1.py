"""Fit an RTS shortlist with extra coordinated routes under the same forecast cap."""

import json
import os
import sys
from collections import defaultdict
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
conflict = import_module("score-contact-slate-conflict-labels-v1")
slate, swap, forecast, paired = conflict.slate, conflict.swap, conflict.forecast, conflict.paired
RECENT = conflict.RUNS / "rts-vox-contact-slate-conflict-v1/nodes/node_0" / conflict.OUTPUT
ASSETS = {**slate.ASSETS, "scorer": Path(__file__).resolve(), "slate": Path(slate.__file__).resolve(),
          "conflict": Path(conflict.__file__).resolve(), "recent": RECENT, "previous_fit": conflict.ASSETS["fit"],
          "fitting": Path(forecast.shortlist.__file__).resolve()}
OUTPUT = "contact-pair-pool-index.json"
SCALE = swap.SCALE
MODES = ("fixed-three", "ordinary-three", "ridge-slate", "ridge-refit", "expanded-frozen", "expanded-refit")


def extra_pairs(battle, pool, prior):
    remaining = set(battle.pairs).difference(pool)
    if not remaining:
        return []
    routes = {key: value for key, value in battle.ordinary.items() if key[0] == 1}
    rank = {key[2]: i for i, key in enumerate(forecast.cascade.ml_rank(routes, prior, len(routes)))}
    covered = {parent for action in pool if action[0] == 4 for parent in action[1:]}

    def priority(order, desired):
        parents = order[1:]
        a, b = sorted(rank[parent] for parent in parents)
        novelty = sum(parent not in covered for parent in parents)
        return abs(desired - novelty), a + b, b, order

    result = []
    for desired in (2, 1):
        if not remaining:
            break
        chosen = min(remaining, key=lambda order: priority(order, desired))
        covered.update(chosen[1:])
        remaining.remove(chosen)
        result.append(chosen)
    return result


def build(state, prior):
    original = slate.build_example(state, prior)
    ordinary = tuple(sorted(forecast.cascade.ml_rank(state.ordinary, prior, slate.LIMIT)))
    pool = set(ordinary)
    for orders in original["alternatives"]:
        pool.update(orders)
    additions = extra_pairs(state, pool, prior) if len(ordinary) == slate.LIMIT else []
    if not additions:
        return original, original, ordinary, additions
    inputs = {action: features[0] for action, features in state.ordinary.items()}
    for pair in (order for order in (*pool, *additions) if order[0] == 4):
        _, left, right = pair
        inputs[pair] = forecast.shortlist.pair_features(inputs[1, 0, left],
                                                        inputs[1, 0, right])[:swap.WIDTH]
    fixed = set(forecast.cascade.fixed_rank(state.ordinary, slate.LIMIT))

    def aggregate(orders):
        values = list(zip(*(inputs[order] for order in orders), strict=True))
        return ([sum(col) for col in values], [max(col) - min(col) for col in values],
                [sum(order[0] == kind for order in orders) for kind in swap.KINDS])

    ordinary_sum, ordinary_spread, ordinary_kinds = aggregate(ordinary)

    def features(orders):
        sums, spread, kinds = aggregate(orders)
        flags = [SCALE, *(SCALE * (count - base) for count, base in zip(kinds, ordinary_kinds, strict=True)),
                 SCALE * len(set(orders).intersection(fixed))]
        return [*flags, *(x - y for x, y in zip(sums, ordinary_sum, strict=True)),
                *(x - y for x, y in zip(spread, ordinary_spread, strict=True))]

    if original["alternatives"]:
        first = next(iter(original["alternatives"]))
        assert features(first) == original["alternatives"][first][0]
    expanded = dict(original["alternatives"])
    # Keep every existing triple and add triples with one additional paired route.
    for pair in additions:
        for rest in combinations(sorted(pool), slate.LIMIT - 1):
            orders = tuple(sorted((*rest, pair)))
            chosen = forecast.select_action(orders, state.short, state.long) or paired.BASE
            expanded[orders] = features(orders), (chosen, state.points[chosen])
    return original, dict(original, alternatives=expanded), ordinary, additions


def score(row, frozen, refit, expanded_refit):
    original, expanded, ordinary, additions = row
    state = original["battle"]
    points = {"fixed-three": original["fixed"][1], "ordinary-three": original["standard"][1]}
    choices = {}
    for name, example, weights in zip(MODES[2:], (original, original, expanded, expanded),
                                      (frozen, refit, frozen, expanded_refit), strict=True):
        choice = conflict.rank_model(example, weights, ordinary)
        choices[name] = choice
        points[name] = example["alternatives"].get(choice, (None, example["standard"]))[1][1]
    base_ceiling = max([original["standard"][1], *(row[1][1] for row in original["alternatives"].values())])
    expanded_ceiling = max([expanded["standard"][1], *(row[1][1] for row in expanded["alternatives"].values())])
    assert base_ceiling <= expanded_ceiling
    return dict(seed=state.seed, family=state.family, deployment=state.deployment, opponent=state.opponent,
                side=state.side, policies=points, choices=choices, additions=additions, oracle=expanded_ceiling,
                previous_oracle=base_ceiling)


def proposal_summary(rows, summary):
    summary["previous_oracle"] = mean(row["previous_oracle"] for row in rows)
    summary["recovered_positions"] = sum(row["oracle"] > row["previous_oracle"] for row in rows)
    summary["mean_added_pairs"] = mean(len(row["additions"]) for row in rows)
    for name, control in (("expanded-frozen", "ridge-slate"), ("expanded-refit", "ridge-refit")):
        policy = summary["policies"][name]
        policy["added_pair_used"] = sum(any(order in row["additions"] for order in row["choices"][name])
                                        for row in rows)
        policy["improved"] = sum(row["policies"][name] > row["policies"][control] for row in rows)
        policy["regressed"] = sum(row["policies"][name] < row["policies"][control] for row in rows)


def report(rows):
    output = swap.with_strata(rows)
    proposal_summary(rows, output)
    for field, groups in output["strata"].items():
        for label, summary in groups.items():
            proposal_summary([row for row in rows if row[field] == label], summary)
    return output


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen expanded pool assets differ from the request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    ridge = json.loads(ASSETS["previous_fit"].read_bytes())["weights"]["ridge-slate"]
    history, difficult = swap.read_battles()
    recent = swap.paired_battles(RECENT, "recent")
    assert all(not ({state.seed for state in left} & {state.seed for state in right})
               for left, right in combinations((history, difficult, recent), 2))
    training = [*history, *recent]
    rows = [build(state, prior) for state in training]
    folds = forecast.trajectory.fitting_folds(training)
    groups = np.asarray([state.seed % 4 for state in training])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    refit, regular_timing = swap.ridge([row[0] for row in rows], folds)
    expanded, expanded_timing = swap.ridge([row[1] for row in rows], folds)
    reports = defaultdict(list)
    for (fold, mask), ordinary_weights, expanded_weights in zip(folds.items(), refit, expanded, strict=True):
        split, _, label = fold.partition("/")
        if label:
            reports[split].extend(score(row, ridge, ordinary_weights, expanded_weights)
                                  for row, seen in zip(rows, mask, strict=True) if not seen)
    reports["difficult"] = [score(build(state, prior), ridge, refit[0], expanded[0]) for state in difficult]
    result = dict(assets=frozen, training=len(training), difficult=len(difficult),
                  reports={split: report(rows) for split, rows in reports.items()},
                  weights={"ridge-refit": refit[0], "expanded-refit": expanded[0]},
                  timing={"restricted": regular_timing, "expanded": expanded_timing})
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"difficult_expanded_points": result["reports"]["difficult"]["policies"]["expanded-refit"]["points"],
                      "difficult": result["reports"]["difficult"]["policies"], "timing": result["timing"]}), flush=True)


if __name__ == "__main__":
    main()
