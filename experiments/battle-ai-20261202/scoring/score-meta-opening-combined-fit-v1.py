"""Learn to use a combined route and salvo in one of the two RTS forecast slots."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
combined = import_module("score-meta-opening-combined-labels-v1")
sparse, transfer, absolute = combined.sparse, combined.transfer, combined.absolute
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-combined-labels-v1/nodes/node_0" / combined.OUTPUT
ASSETS = {**combined.ASSETS, "scorer": Path(__file__).resolve(), "combined_reader": combined.ASSETS["scorer"],
          "combined_labels": SOURCE}
OUTPUT = "meta-opening-combined-fit-index.json"
MODES = ("fixed-320", "combine-fixed-route", "distance-prior", "learned", "learned-risk", "replacement-oracle")
MARGIN = 0.035
HARM_COST = 1.5


def inputs(row, geometry):
    states = np.asarray(row["context"]) / 127
    scale = sparse.fresh.horizon.pairwise.CANDIDATE_SCALES
    descriptions = {a: np.clip(v / scale, 0, 1) for a, v in geometry.items()}
    fixed = set(row["fixed"])
    normal = np.eye(len(sparse.corpus.ACTIONS))
    family = np.eye(len(combined.COMBINED))
    values, kinds = {}, {}
    for i, pair in enumerate(row["pairs"][1:], 1):
        edited, = (a for a in pair if a in combined.COMBINED)
        keep, = (a for a in pair if a != edited)
        omitted, = fixed - {keep}
        parent = combined.COMBINED[edited]
        kind = (edited, omitted == parent)
        kinds[i] = kind
        route = descriptions[edited]
        values[i] = np.concatenate((
            [1, kind[1]], states, normal[keep], normal[omitted],
            family[edited - len(sparse.corpus.ACTIONS)], route,
            route - descriptions[parent], route - descriptions[omitted], descriptions[keep],
        ))
    return values, kinds


def read_states():
    record = json.loads(SOURCE.read_bytes())
    examples = []
    for job in record["jobs"]:
        for table in job["tables"].values():
            assert transfer.digest(SOURCE.parent / table["table"]) == table["sha256"]
        details = sparse.load_rows(SOURCE.parent / job["tables"]["features"]["table"])
        cases = {(c["arena"], s["side"]): s for c in job["cases"] if c["opponent"] == "v18" for s in c["states"]}
        for row in job["observations"]:
            arena, side = row["arena"], row["side"]
            geometry = {a: np.asarray(json.loads(details[arena, side, a]["candidate_features"]))
                        for a in range(combined.ACTION_COUNT)}
            x, kinds = inputs(row, geometry)
            targets = np.asarray([[row["terminal"][opp][str(action)] for action, _ in row["chosen"]]
                                  for opp in sparse.OPPONENTS])
            metric = targets[:, [0]]
            _, family, _ = transfer.ARENA.fullmatch(arena).groups()
            check = cases[arena, side]
            assert check["outcomes"][0] == targets[0, 0]
            direct = next((i for i in kinds if kinds[i][1]), 0)
            assert check["actions"][1] == row["chosen"][direct][0]
            examples.append(dict(seed=job["seed"], mixed=job["mixed"], family=family,
                                 arena=arena, side=side, direct=direct, far=row["context"][10] >= 64,
                                 inputs=x, kinds=kinds, targets=targets,
                                 delta=(targets - metric) / 2, chosen=row["chosen"]))
    assert len(examples) == 120
    return examples


def fit(rows, folds):
    examples = [(i, vector, r["delta"][:, a], 1 / len(r["inputs"]))
                for i, r in enumerate(rows) for a, vector in r["inputs"].items()]
    owners, x, delta, mass = map(np.asarray, zip(*examples, strict=True))
    mask = np.asarray(list(folds.values()))[:, owners] * mass
    penalty = np.eye(x.shape[1]) * 4
    penalty[0, 0] = 2
    costs = (delta.mean(axis=1), (np.maximum(delta, 0) - HARM_COST * np.maximum(-delta, 0)).mean(axis=1))
    heads, timing = absolute.actor.fit.model.forecast.shortlist.fit([(x, mask, target, penalty) for target in costs], True)
    return dict(zip(folds, zip(*heads, strict=True), strict=True)), dict(
        timing, examples=len(delta), mean_gain=int(np.sum(costs[0] > 0)), mean_harm=int(np.sum(costs[0] < 0)))


def distance_priors(rows, mask):
    totals = {False: {}, True: {}}
    for r, available in zip(rows, mask, strict=True):
        if not available:
            continue
        for i, kind in r["kinds"].items():
            values = totals[r["far"]].setdefault(kind, [0.0, 0])
            values[0] += r["delta"][:, i].mean()
            values[1] += 1
    return {far: {kind: total / count for kind, (total, count) in values.items()} for far, values in totals.items()}


def cautious(options, cutoff):
    choice = min(options, key=lambda a: (-options[a], a), default=0)
    return choice if choice and options[choice] >= cutoff else 0


def report(rows, weights, priors, fold):
    cases, forecast = {}, dict.fromkeys(MODES, 0)
    for r in rows:
        name = fold(r)
        bank = weights[name]
        prior = {i: priors[name][r["far"]].get(k, 0.0) for i, k in r["kinds"].items()}
        estimates = [{i: x @ coef / absolute.VALUE_SCALE for i, x in r["inputs"].items()} for coef in bank]
        selected = [0, r["direct"], cautious(prior, MARGIN), *(cautious(x, MARGIN) for x in estimates)]
        arena, family, side, mixed = (r[k] for k in ("arena", "family", "side", "mixed"))
        cluster = combined.SEEDS.index(r["seed"]) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family)
        for opponent, truth in zip(sparse.OPPONENTS, r["targets"], strict=True):
            oracle = int(np.argmax(truth))
            choices = [*selected, oracle]
            case = cases.setdefault((mixed, arena, opponent), dict(
                seed=cluster, generation_seed=r["seed"], mixed=mixed, arena=arena, family=family,
                roster=absolute.ROSTERS[mixed], deployment="approach" if arena.startswith("approach") else "close",
                opponent=opponent, states=[]))
            case["states"].append(dict(side=side, actions=[r["chosen"][i][0] for i in choices],
                                        outcomes=[int(truth[i]) for i in choices], replacements=choices))
            if opponent == "v18":
                for mode, i in zip(MODES, choices, strict=True):
                    forecast[mode] += r["chosen"][i][1]
    case_list = list(cases.values())
    groups = {name: {key: absolute.points(group, MODES)
                     for key, group in absolute.audit.grouped(case_list, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("opponent", "family")),
                                   ("deployment", ("opponent", "deployment")), ("roster", ("opponent", "roster")))}
    comparisons = {}
    for opponent in sparse.OPPONENTS:
        group = [c for c in case_list if c["opponent"] == opponent]
        for arm in MODES[3:5]:
            for base in MODES[:3]:
                comparisons[f"{opponent}/{arm}/{base}"] = absolute.audit.paired(group, arm, base, MODES)
    absolute.audit.adjust_holm(comparisons)
    data = dict(groups=groups, comparisons=comparisons, cases=case_list)
    data["work_v18_forecast"] = forecast
    data["replacement_counts"] = {mode: sum(r["replacements"][i] != 0 for c in case_list if c["opponent"] == "v18"
                                           for r in c["states"]) for i, mode in enumerate(MODES)}
    return data


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen combined opening fit inputs differ from the request")
    rows = read_states()
    splits = {key: sorted({r[key] for r in rows}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(rows), **{f"{key}/{value}": [r[key] != value for r in rows]
             for key, groups in splits.items() for value in groups}}
    bank, timing = fit(rows, folds)
    priors = {name: distance_priors(rows, mask) for name, mask in folds.items()}
    reports = {key: report(rows, bank, priors, lambda row: f"{key}/{row[key]}") for key in splits}
    result = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, weights=bank["full"], margin=MARGIN)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    scores = reports["seed"]["groups"]["opponent"]
    print(json.dumps({"objective": scores["v18"]["learned"] - scores["v18"]["fixed-320"],
                      "point_groups": {key: r["groups"]["opponent"] for key, r in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
