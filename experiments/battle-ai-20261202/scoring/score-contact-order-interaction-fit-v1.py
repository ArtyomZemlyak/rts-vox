"""Compare additive and interaction-aware selection of an RTS paired route."""

import json
import os
import sys
from collections import defaultdict
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
study = import_module("score-contact-order-interactions-v1")
audit = import_module("score-contact-forecast-transfer-summary-v1")
paired, BASE = study.paired, study.BASE
forecast = paired.forecast
scale, weight_scale = forecast.phase.FEATURE_SCALE, forecast.phase.WEIGHT_SCALE
prior_path = study.opening.ASSETS["prior"]
label_report = study.opening.LAB / "runs/rts-vox-order-interactions-v1/nodes/node_0" / study.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "study": study.ASSETS["scorer"],
          "label_report": label_report, "paired_reader": study.ASSETS["paired_reader"],
          "selection": Path(forecast.__file__).resolve(), "solver": Path(forecast.shortlist.__file__).resolve(),
          "audit": Path(audit.__file__).resolve(), "prior": prior_path, **study.OPENINGS}
OUTPUT = "contact-order-interaction-fit-index.json"
POLICIES = ("fixed-three", "ordinary-three", "fixed-pair", "additive-pair", "interaction-pair")
MARGIN = 35 * scale * weight_scale // 1000


def build(cohort, case, side, orders, prior):
    features = {a: (row.features,) for a, row in orders.items() if a[0] in range(3)}
    points = {a: (row.outcome + 1) / 2 for a, row in orders.items()}
    short = {a: row.trajectory[:3] for a, row in orders.items()}
    long = {a: row.trajectory[3:4] for a, row in orders.items()}
    fixed = forecast.cascade.fixed_rank(features, 3)
    ordinary = forecast.cascade.ml_rank(features, prior, 3)
    pairs = {}
    for action, score in points.items():
        if action[0] == 4:
            left, right = study.components(action)
            proposal = forecast.shortlist.pair_features(features[left][0], features[right][0])
            pairs[action] = proposal, score - points[left] - points[right] + points[BASE]
    return dict(case, cohort=cohort, side=side, points=points, features=features, pairs=pairs, fixed=fixed,
                ordinary=ordinary, short=short, long=long)


def gather(prior):
    rows = []
    seen = set()
    seed_cohorts = {}
    for cohort, path in study.OPENINGS.items():
        source = json.loads(path.read_bytes())
        assert source["checkpoints"] == paired.CHECKPOINTS and source["decision_stage"] == "first-sight"
        for case in source["cases"]:
            assert seed_cohorts.setdefault(case["seed"], cohort) == cohort
            for side, orders in paired.read_table(path.parent / case["table"], case).items():
                key = case["seed"], case["opponent"], side
                assert key not in seen
                seen.add(key)
                rows.append(build(cohort, case, side, orders, prior))
    return rows


def batch(rows, folds, examples, regularization):
    data = [(i, inputs, y, 1 / len(records)) for i, row in enumerate(rows)
            if (records := examples(row)) for inputs, y in records]
    owners, inputs, outcomes, masses = zip(*data, strict=True)
    x = np.asarray(inputs) / scale
    mass = np.asarray(list(folds.values()))[:, owners] * masses
    penalty = np.eye(x.shape[1]) * regularization
    return x, mass, np.asarray(outcomes), penalty


def train(rows):
    folds = {"full": [True] * len(rows)}
    for field in ("cohort", "family"):
        values = [row[field] for row in rows]
        folds.update({f"{field}/{key}": [value != key for value in values] for key in sorted(set(values))})
    orders = [batch(rows, folds, lambda row: [(x[0], row["points"][a] - row["points"][BASE])
                                             for a, x in row["features"].items() if a[0] == kind], 4)
              for kind in range(3)]
    contrast = batch(rows, folds, lambda row: list(row["pairs"].values()), 12)
    banks, timing = forecast.shortlist.fit([*orders, contrast], True)
    return folds, dict(zip(folds, zip(*banks, strict=True), strict=True)), timing


def select(row, singleton_weights, pair_weights):
    def dot(features, weights):
        return sum(x * coef for x, coef in zip(features, weights, strict=True))

    def value(action):
        return dot(row["features"][action][0], singleton_weights[action[0]])

    regular = row["ordinary"]
    if len(regular) < 3 or not row["pairs"]:
        return regular, regular, regular
    incumbent = value(regular[-1])
    additive = {}
    interactions = {}
    for action, (features, _) in row["pairs"].items():
        additive[action] = sum(map(value, study.components(action)))
        interactions[action] = additive[action] + dot(features, pair_weights)

    def replace_one(scores):
        best = min(scores, key=lambda a: (-scores[a], a))
        return [*regular[:2], best] if scores[best] >= incumbent + MARGIN else regular

    fixed = min(row["pairs"], key=lambda a: (a[1] + a[2], a))
    return [*regular[:2], fixed], replace_one(additive), replace_one(interactions)


def evaluate(row, bank):
    def replay(slate):
        return forecast.select_action(slate, row["short"], row["long"]) or BASE

    ordinary = row["ordinary"]
    slates = [row["fixed"], ordinary, *select(row, bank[:3], bank[3])]
    accepted = [replay(slate) for slate in slates]
    outcomes = [int(2 * row["points"][action] - 1) for action in accepted]
    best_slot = max([row["points"][accepted[1]], *(row["points"][replay([*ordinary[:2], a])]
                                                 for a in row["pairs"] if len(ordinary) == 3)])
    return dict(side=row["side"], outcomes=outcomes, actions=accepted, slates=slates, slot_oracle=best_slot,
                work=[[160 * (len(slate) + 1) if slate else 0, 0, 0] for slate in slates])


def summarize(cases):
    games = [row for case in cases for row in case["states"]]
    parent = "ordinary-three"
    comparisons = {name: audit.compare(cases, name, parent, POLICIES) for name in POLICIES[2:]}
    comparisons.update({f"{name}/fixed-three": audit.compare(cases, name, "fixed-three", POLICIES)
                        for name in POLICIES[3:]})
    comparisons["interaction-pair/additive-pair"] = audit.compare(cases, "interaction-pair", "additive-pair", POLICIES)
    audit.adjust_holm(comparisons)
    for stats in comparisons.values():
        stats["nominal_first_window_ticks"] = stats.pop("forecast_ticks")
    return dict(games=len(games), slot_oracle=mean(row["slot_oracle"] for row in games),
                points={name: mean((row["outcomes"][i] + 1) / 2 for row in games) for i, name in enumerate(POLICIES)},
                pairs_offered={name: sum(any(a[0] == 4 for a in row["slates"][i]) for row in games)
                               for i, name in enumerate(POLICIES[2:], start=2)},
                pairs_applied={name: sum(row["actions"][i][0] == 4 for row in games)
                               for i, name in enumerate(POLICIES[2:], start=2)}, comparisons=comparisons)


def validated_folds(rows, folds, banks):
    split = defaultdict(dict)
    for fold, seen in folds.items():
        group, _, hold = fold.partition("/")
        if not hold:
            continue
        for row, trained in zip(rows, seen, strict=True):
            if trained:
                continue
            key = row["seed"], row["opponent"]
            fields = ("seed", "family", "deployment", "opponent", "mixed", "cohort")
            case = split[group].setdefault(key, {**{field: row[field] for field in fields}, "states": []})
            case["states"].append(evaluate(row, banks[fold]))
    reports = {}
    for group, values in split.items():
        cases = list(values.values())
        audit.normalize(cases, POLICIES)
        assert 2 * len(cases) == len(rows)
        reports[group] = dict(summary=summarize(cases), strata={field: {key: summarize(subset)
                                                                       for key, subset in audit.grouped(cases, (field,)).items()}
                                                               for field in ("family", "cohort")}, cases=cases)
    return reports


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen pair fit inputs differ from the request")
    assert json.loads(label_report.read_bytes())["reports"]["first"]["fit_pair_model"]
    prior = list(map(int, prior_path.read_text(encoding="ascii").strip().split(",")))
    rows = gather(prior)
    folds, banks, timing = train(rows)
    reports = validated_folds(rows, folds, banks)
    result = dict(assets=frozen, policies=POLICIES, timing=timing, margin_points=MARGIN / (scale * weight_scale),
                  full_model=banks["full"], reports=reports)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["cohort"]["summary"]["points"]["interaction-pair"],
                      "points": {name: report["summary"]["points"] for name, report in reports.items()},
                      "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
