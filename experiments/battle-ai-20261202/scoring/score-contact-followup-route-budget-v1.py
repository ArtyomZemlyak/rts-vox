"""Compare three 40-tick second routes with one 80-tick route within 160 ticks."""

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
fit = import_module("score-contact-followup-phase-fit-v1")
BASE, audit = fit.BASE, fit.audit
ASSETS = {"scorer": Path(__file__).resolve(), "fit": fit.ASSETS["scorer"], "source": fit.SOURCE,
          "prior": fit.PRIOR, "solver": fit.ASSETS["solver"], "observation": fit.ASSETS["observation"]}
OUTPUT = "contact-followup-route-budget-index.json"
MODES = ("continue", "fixed-one-80", "prior-one-80", "fixed-three-40", "mixed-three-40", "learned-three-40")


def frame_value(root, route):
    a, b = root["trace"][0], route["trace"][0]
    root_known, route_known = min(a[4:6]) == 0, min(b[4:6]) == 0
    if root_known and route_known:
        return (b[1] - a[1]) / 2
    if (root_known and a[1] == 1) or (route_known and b[1] == -1):
        return 0
    return None


def vectors(root, route):
    r, a = root["telemetry"][0], route["telemetry"][0]
    return np.array([*route["inputs"][0], *fit.old_fit.observation(root["trace"][0], route["trace"][0]), *r, *(a - r)])


def train(rows):
    folds = {f"seed/{i}": [row["cohort"] == "recorded" or row["seed"] % 4 != i for row in rows] for i in range(4)}
    for family in sorted({row["family"] for row in rows}):
        folds[f"family/{family}"] = [row["family"] != family for row in rows]
    training = [(i, route["inputs"][0], vectors(row["root"], route), frame_value(row["root"], route) is None,
                 (row["points"][key] - row["points"][BASE]) / 2,
                 (1.0 if row["cohort"] == "current" else 0.6) / len(row["routes"]))
                for i, row in enumerate(rows) for key, route in row["routes"].items()]
    owners, static, preview, uncertain, outcome, weight = zip(*training, strict=True)
    masses = np.asarray(list(folds.values()))[:, owners] * weight
    y = np.asarray(outcome)
    batches = []
    for inputs, w in ((static, masses), (preview, masses * uncertain)):
        x = np.asarray(inputs)
        regularization = np.eye(x.shape[1]) * 8
        regularization[0, 0] = 2
        batches.extend((x, w, target, regularization) for target in (np.maximum(y, 0), np.maximum(-y, 0)))
    bank, timing = fit.model.forecast.shortlist.fit(batches, True)
    return dict(zip(folds, zip(*bank, strict=True), strict=True)), timing


def decide(row, bank, prior):
    root, routes, points = row["root"], row["routes"], row["points"]
    fixed = sorted(routes)
    standard = sorted(routes, key=lambda a: (-fit.model.value(routes[a]["static"], prior), a))
    learned = sorted(routes, key=lambda a: (-fit.risk(routes[a]["inputs"][0], bank[:2]), a))
    mixed = list(dict.fromkeys([*fixed[:1], *standard[:1], *learned]))[:3]
    slates = ([], fixed[:1], standard[:1], fixed[:3], mixed, mixed)
    actions, work = [], []
    for i, candidates in enumerate(slates):
        t = 1 if i in (1, 2) else 0
        scores = {}
        ticks = [0] * 5
        if candidates:
            ticks[0] = root["trace"][t][0]
        for action in candidates:
            route = routes[action]
            ticks[2] += route["trace"][t][0]
            ticks[4] += 1
            if i == 5:
                score = frame_value(root, route)
                if score is None:
                    score = fit.risk(vectors(root, route), bank[2:])
                margin = fit.MARGIN
            else:
                score = round(route["trace"][t][-1] - root["trace"][t][-1], 6)
                margin = fit.ph.MARGIN
            if score >= margin:
                scores[action] = score
        assert sum(ticks[:3]) <= 160
        actions.append(min(scores, key=lambda a: (-scores[a], a), default=BASE))
        work.append(ticks)
    return dict(side=row["side"], outcomes=[points[action] for action in actions], actions=actions, work=work,
                oracle=[max(points[a] for a in (BASE, *slate)) for slate in slates], slates=slates)


def summarize(cases):
    states = [state for case in cases for state in case["states"]]
    points = {}
    for i, mode in enumerate(MODES):
        points[mode] = dict(realized=mean((r["outcomes"][i] + 1) / 2 for r in states),
                            oracle=mean((r["oracle"][i] + 1) / 2 for r in states),
                            ticks=sum(sum(r["work"][i][:3]) for r in states))
    comparisons = {name: audit.compare(cases, name, "fixed-one-80", MODES) for name in MODES[2:]}
    audit.adjust_holm(comparisons)
    return dict(games=len(states), points=points, comparisons=comparisons)


def report(rows, banks, prior, split):
    cases = {}
    for row in rows:
        if row["cohort"] == "current":
            group = row["seed"] % 4 if split == "seed" else row["family"]
            case = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in fit.phases.KEYS}, "states": []})
            case["states"].append(decide(row, banks[f"{split}/{group}"], prior))
    cases = list(cases.values())
    audit.normalize(cases, MODES)
    return dict(summary=summarize(cases), family={key: summarize(group) for key, group in audit.grouped(cases, ("family",)).items()},
                cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: fit.model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen route-budget inputs differ from the request")
    prior = list(map(int, fit.PRIOR.read_text(encoding="ascii").strip().split(",")))
    rows = fit.load()
    banks, timing = train(rows)
    reports = {split: report(rows, banks, prior, split) for split in ("seed", "family")}
    result = dict(assets=frozen, modes=MODES, timing=timing, reports=reports)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["learned-three-40"]["realized"],
                      "points": {name: r["summary"]["points"] for name, r in reports.items()}, "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
