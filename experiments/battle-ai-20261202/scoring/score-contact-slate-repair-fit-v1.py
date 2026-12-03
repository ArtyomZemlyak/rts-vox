"""Fit selective one-order repairs to a frozen RTS slate using exact counterfactual outcomes."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
labels = import_module("score-contact-slate-repair-labels-v1")
conflict = import_module("score-contact-slate-conflict-labels-v1")
audit = import_module("score-contact-forecast-transfer-summary-v1")
swap, slate, forecast, paired = conflict.swap, conflict.slate, labels.forecast, labels.paired
LAB = labels.LAB
TEST = LAB / "runs/rts-vox-slate-repair-labels-v1/nodes/node_0" / labels.OUTPUT
RIDGE = LAB / "runs/rts-vox-contact-ridge-corpus-v1/nodes/node_0/contact-ridge-corpus-index.json"
CONFLICT = LAB / "runs/rts-vox-contact-slate-conflict-v1/nodes/node_0" / conflict.OUTPUT
ASSETS = {**swap.ASSETS, "scorer": Path(__file__).resolve(), "test": TEST, "ridge": RIDGE, "conflict_corpus": CONFLICT,
          "labels": Path(labels.__file__).resolve(), "slate_selector": Path(slate.__file__).resolve(),
          "conflict_selector": Path(conflict.__file__).resolve(), "prior": labels.native.PRIOR,
          "frozen_slate": labels.native.FIT, "audit_reader": Path(audit.__file__).resolve(),
          "ridge_solver": Path(forecast.shortlist.__file__).resolve()}
OUTPUT = "contact-slate-repair-fit-index.json"
BASE = labels.BASE
MODES = ("fixed-three", "ordinary-three", "ridge-slate", "simple-repair", "net-repair", "risk-repair")
MARGIN_UNITS = 350
HARM_COST = 1.5
SCALE = swap.SCALE
WEIGHT_SCALE = forecast.phase.WEIGHT_SCALE


def components(action):
    kind, a, b = action
    if kind == 0:
        return {(0, a)}
    if kind == 1:
        return {(1, b)}
    if kind == 2:
        return {(0, a), (1, b)}
    return {(1, a), (1, b)}


def inputs_for(action, ordinary):
    if action[0] != 4:
        return np.asarray(ordinary[action][0], dtype=np.int64)
    return np.asarray(forecast.shortlist.pair_features(ordinary[1, 0, action[1]][0],
                                                      ordinary[1, 0, action[2]][0])[:swap.WIDTH], dtype=np.int64)


def example(fixed, chosen, options, ordinary, prior, incumbent, baseline):
    by_action = {a: inputs_for(a, ordinary) for a in set(fixed) | set(chosen)}
    support = {a: int(v @ prior) for a, v in by_action.items()}
    records = {}
    for add, drop, candidate, point in options:
        retained = tuple(a for a in chosen if a != drop)
        seen = set().union(*(components(a) for a in retained))
        flags = [SCALE,
                 *(SCALE * (add[0] == k) for k in swap.KINDS), *(SCALE * (drop[0] == k) for k in swap.KINDS),
                 SCALE * (2 - fixed.index(add)) // 2, SCALE * len(components(add) - seen) // 2,
                 SCALE * len(components(drop) - seen) // 2,
                 max(-2 * SCALE, min(2 * SCALE, int((support[add] - support[drop]) / WEIGHT_SCALE))),
                 max(-2 * SCALE, min(2 * SCALE, int(support[drop] / WEIGHT_SCALE)))]
        change = by_action[add] - by_action[drop]
        retained_mean = np.trunc(np.asarray([by_action[a] for a in retained]).mean(axis=0)).astype(np.int64)
        relation = by_action[add] - retained_mean
        context = by_action[add][[1, 2, 3, *range(forecast.phase.FEATURE_COUNT, forecast.phase.FEATURE_COUNT + 8)]]
        records[add, drop] = (np.concatenate((flags, change, relation, context)), candidate, point)
    if records:
        first_missing = next(a for a in fixed if a not in chosen)
        drop = min(chosen, key=lambda a: (support[a], a))
        _, simple, simple_point = records[first_missing, drop]
    else:
        simple, simple_point = incumbent, baseline
    return dict(records=records, simple=simple, simple_point=simple_point)


def historical(prior, champion, excluded):
    earlier, difficult = swap.read_battles()
    full = [*earlier, *difficult, *swap.paired_battles(RIDGE, "ridge-corpus"), *swap.paired_battles(CONFLICT, "conflict")]
    # Prefer the last, fully observed branch set when the same state occurs more than once.
    battles = {forecast.cascade.state_key(battle): battle for battle in full if battle.seed not in excluded}
    for battle in battles.values():
        event = slate.build_example(battle, prior)
        fixed = tuple(forecast.cascade.fixed_rank(battle.ordinary, 3))
        ordinary = tuple(sorted(forecast.cascade.ml_rank(battle.ordinary, prior, 3)))
        chosen = conflict.rank_model(event, champion, ordinary)

        def replay(orders):
            action = forecast.select_action(orders, battle.short, battle.long) or BASE
            return action, battle.points[action]

        incumbent, baseline = replay(chosen)
        options = [(add, drop, *replay(orders)) for add, drop, orders in labels.replacements(fixed, chosen)]
        alternate = example(fixed, chosen, options, battle.ordinary, prior, incumbent, baseline)
        yield dict(seed=battle.seed, family=battle.family, deployment=battle.deployment, opponent=battle.opponent,
                   side=battle.side, cohort=battle.cohort, baseline=baseline, incumbent=incumbent,
                   fixed=replay(fixed)[1], ordinary=replay(ordinary)[1], **alternate)


def load_test(cases, prior):
    for case in cases:
        scope = tuple(case[field] for field in labels.telemetry.FIELDS)
        paths = {name: TEST.parent / name for name in (case["scout"], case["labels"])}
        if {name: paired.digest(path) for name, path in paths.items()} != case["tables"]:
            raise ValueError(f"Native repair files differ from their digest in {case['seed']}")
        old, _ = labels.telemetry.read(paths[case["scout"]], scope, telemetry=False)
        measured, _ = labels.telemetry.read(paths[case["labels"]], scope, telemetry=False)
        states = []
        for state in case["states"]:
            side = state["side"]
            fixed, _, chosen = (tuple(map(tuple, choices)) for choices in state["slates"])
            ordinary = {a: (row[0],) for a, row in old[side].items() if a[0] in range(3)}
            options = []
            for entry in state["alternatives"]:
                add, drop, action = (tuple(entry[key]) for key in ("add", "drop", "action"))
                assert action == labels.replay(tuple(sorted((set(chosen) - {drop}) | {add})), measured[side])
                assert measured[side][action][1] == entry["points"]
                options.append((add, drop, action, entry["points"]))
            baseline = state["points"][3]
            incumbent = tuple(state["actions"][3])
            alt = example(fixed, chosen, options, ordinary, prior, incumbent, baseline)
            states.append(dict(side=side, baseline=baseline, incumbent=incumbent,
                               fixed=state["points"][1], ordinary=state["points"][2], **alt))
        yield dict(case, states=states)


def train(rows):
    seeds = np.asarray([row["seed"] for row in rows])
    families = np.asarray([row["family"] for row in rows])
    folds = {"full": np.ones(len(rows), dtype=bool),
             **{f"seed/{i}": seeds % 4 != i for i in sorted(set(seeds % 4))},
             **{f"family/{name}": families != name for name in sorted(set(families))}}
    data = [(i, values[0], values[2] - row["baseline"], 1 / len(row["records"]))
            for i, row in enumerate(rows) for values in row["records"].values()]
    owners, features, values, mass = zip(*data, strict=True)
    x, y = np.asarray(features) / SCALE, np.asarray(values)
    weights = np.asarray(list(folds.values()))[:, owners] * mass
    balanced = weights.copy()
    labels_for_examples = families[np.asarray(owners)]
    for i, included in enumerate(folds.values()):
        subset = sorted(set(families[included]))
        for family in subset:
            mask = labels_for_examples == family
            denominator = balanced[i, mask].sum()
            if denominator > 0:
                balanced[i, mask] *= weights[i].sum() / (len(subset) * denominator)
    penalty = np.diag([3] * 14 + [14] * (x.shape[1] - 14))
    banks, timing = forecast.shortlist.fit([(x, weights, y, penalty),
                                            (x, balanced, np.maximum(0, y), penalty),
                                            (x, balanced, np.maximum(0, -y), penalty)], True)
    fitted = dict(zip(folds, zip(*banks, strict=True), strict=True))
    return fitted, dict(timing, examples=len(y), improved=int((y > 0).sum()), harmed=int((y < 0).sum()),
                        training_games=len(rows), training_seeds=len(set(seeds)))


def choose(row, bank):
    outcomes = [row["fixed"], row["ordinary"], row["baseline"], row["simple_point"]]
    actions = [row["incumbent"], row["simple"]]
    picks = []
    for risk in (False, True):
        forecasts = {}
        for key, (x, _, _) in row["records"].items():
            net, benefit, harm = [int(x @ weights) for weights in bank]
            value = 2 * max(0, benefit) - 3 * max(0, harm) if risk else 2 * net
            if value >= 2 * MARGIN_UNITS * SCALE:
                forecasts[key] = value
        best = min(forecasts, key=lambda key: (-forecasts[key], key), default=None)
        _, action, point = row["records"][best] if best is not None else (None, row["incumbent"], row["baseline"])
        picks.append(best)
        actions.append(action)
        outcomes.append(point)
    return dict(side=row["side"], outcomes=[int(round(p * 2 - 1)) for p in outcomes], actions=actions, picks=picks)


def assess(cases):
    states = [s for c in cases for s in c["states"]]
    return dict(games=len(states), points={name: mean((row["outcomes"][i] + 1) / 2 for row in states)
                                          for i, name in enumerate(MODES)},
                against_ridge={name: dict(**audit.paired(cases, name, "ridge-slate", MODES),
                                          improved=sum(r["outcomes"][i] > r["outcomes"][2] for r in states),
                                          harmed=sum(r["outcomes"][i] < r["outcomes"][2] for r in states))
                               for i, name in enumerate(MODES)})


def grouped(rows, fitted, split):
    held = []
    for row in rows:
        fold = f"seed/{row['seed'] % 4}" if split == "seed" else f"family/{row['family']}"
        held.append(choose(row, fitted[fold]))
    # Training corpora can contain a different number of games per map; only compare WDL here.
    return {name: mean((row["outcomes"][i] + 1) / 2 for row in held)
            for i, name in enumerate(MODES)}


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen repair fit inputs differ from the request")
    prior = list(map(int, labels.native.PRIOR.read_text(encoding="ascii").strip().split(",")))
    champion = json.loads(labels.native.FIT.read_bytes())["weights"]["ridge-slate"]
    cases = json.loads(TEST.read_bytes())["cases"]
    train_rows = list(historical(prior, champion, {case["seed"] for case in cases}))
    fitted, timing = train(train_rows)
    results = [dict(case, states=[choose(row, fitted["full"]) for row in case["states"]]) for case in load_test(cases, prior)]
    overall = assess(results)
    strata = {field: {str(key): assess([c for c in results if c[field] == key])
                      for key in sorted({c[field] for c in results})}
              for field in ("family", "deployment", "mixed", "opponent")}
    output = dict(assets=frozen, margin=MARGIN_UNITS / WEIGHT_SCALE, harm_cost=HARM_COST, timing=timing, weights=fitted["full"],
                  training={split: grouped(train_rows, fitted, split) for split in ("seed", "family")},
                  held=overall, strata=strata, modes=MODES, cases=results)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["risk-repair"], "held": overall, "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
