"""Learn the next forecast's ranking from the 80-tick observations."""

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
progressive = import_module("score-contact-followup-progressive-v1")
extension, fit = progressive.extension, progressive.fit
long, audit, BASE = progressive.long, progressive.audit, progressive.BASE
ASSETS = {**progressive.ASSETS, "scorer": Path(__file__).resolve(), "progressive": progressive.ASSETS["scorer"]}
OUTPUT = "contact-followup-distill-index.json"
MODES = ("fixed-80", "all-three-320", "fixed-80-1", "fixed-160-1", "distill-80-1", "distill-80-1-guard")
SCALE = 250
SWITCH_MARGIN = 0.08


def current_margin(row, action):
    return np.clip(extension.margin(row["root"], row["routes"][action], 1) / SCALE, -1, 1)


def train(rows):
    folds = {"full": [True] * len(rows)}
    for k in range(4):
        folds[f"seed/{k}"] = [r["cohort"] == "recorded" or r["seed"] % 4 != k for r in rows]
    for family in sorted({r["family"] for r in rows}):
        folds[f"family/{family}"] = [r["family"] != family for r in rows]
    folds["cohort/recorded"] = [r["cohort"] == "recorded" for r in rows]
    cases = []
    for i, row in enumerate(rows):
        options = [a for a, route in row["routes"].items() if progressive.eligible(row["root"], route, 1)]
        for action in options:
            route = row["routes"][action]
            future = np.clip(extension.margin(row["root"], route, 2) / SCALE, -1, 1)
            cases.append((i, progressive.vectors(row["root"], route, 1), future - current_margin(row, action),
                          (1 if row["cohort"] == "current" else 0.6) / len(options)))
    owners, inputs, targets, mass = zip(*cases, strict=True)
    x = np.asarray(inputs)
    y = np.asarray(targets)
    w = np.asarray(list(folds.values()))[:, owners] * mass
    pen = np.eye(x.shape[1]) * 8
    pen[0, 0] = 2
    (weights,), timing = fit.model.forecast.shortlist.fit([(x, w, y, pen)], True)
    return dict(zip(folds, weights, strict=True)), dict(timing, examples=len(y))


def decide(row, weights, guarded):
    root, routes = row["root"], row["routes"]
    if not routes:
        return BASE, [0] * 5, []
    elapsed = root["trace"][1][0]
    if extension.resolved(root["trace"][1]) == 1:
        return BASE, [elapsed, 0, 0, 0, 0], []
    scored = {}
    uncorrected = {}
    for action, route in routes.items():
        if progressive.eligible(root, route, 1):
            win = extension.resolved(route["trace"][1]) == 1
            margin = current_margin(row, action)
            real_margin = extension.margin(root, route, 1)
            x = progressive.vectors(root, route, 1)
            correction = float(np.asarray(weights) @ x) / fit.model.forecast.phase.WEIGHT_SCALE
            scored[action] = win, margin + correction, real_margin
            uncorrected[action] = win, real_margin
    candidate = min(scored, key=lambda a: (*(-v for v in scored[a]), a), default=BASE)
    if guarded and candidate != BASE:
        anchor = min(uncorrected, key=lambda a: (*(-v for v in uncorrected[a]), a))
        if scored[candidate][0] == scored[anchor][0] and scored[candidate][1] - scored[anchor][1] < SWITCH_MARGIN:
            candidate = anchor
    finalists = [candidate] if candidate != BASE else []
    ticks = [root["trace"][3][0] if finalists else elapsed, 0,
             sum(route["trace"][3 if a == candidate else 1][0] for a, route in routes.items()), 0, len(routes)]
    return progressive.pick(root, routes, finalists), ticks, finalists


def select_trials(row, weights):
    root, routes = row["root"], row["routes"]
    stock = [row["ticks80"][0], 0, row["ticks80"][1], 0, int(bool(routes))]
    wide = [root["trace"][3][0], 0, sum(r["trace"][3][0] for r in routes.values()), 0, len(routes)] if routes else [0] * 5
    trials = [(row["fast"], stock, [row["first"]] if routes else []), (progressive.pick(root, routes, routes), wide, sorted(routes))]
    trials.extend(progressive.decide(row, i, 1, (), False) for i in (1, 2))
    trials.extend(decide(row, weights, guarded) for guarded in (False, True))
    return trials


def policies(row, weights):
    trials = select_trials(row, weights)
    return dict(side=row["side"], outcomes=[row["points"][a] for a, _, _ in trials],
                actions=[a for a, _, _ in trials], work=[ticks for _, ticks, _ in trials],
                finalists=[keys for _, _, keys in trials])


def assess(rows, banks, split):
    cases = {}
    for row in rows:
        if row["cohort"] != "current":
            continue
        group = {"cohort": "recorded", "family": row["family"], "seed": row["seed"] % 4}[split]
        case = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in long.phases.KEYS}, "states": []})
        case["states"].append(policies(row, banks[f"{split}/{group}"]))
    configs = list(cases.values())
    return dict(summary=summarize(configs), cases=configs)


def summarize(cases):
    audit.normalize(cases, MODES)
    states = [r for case in cases for r in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)}
    ticks = {name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)}
    comparisons = {f"{arm}/{reference}": audit.compare(cases, arm, reference, MODES)
                   for arm in MODES[4:] for reference in ("fixed-80", "fixed-80-1", "fixed-160-1")}
    audit.adjust_holm(comparisons)
    return dict(points=points, ticks=ticks, comparisons=comparisons)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen follow-up distillation inputs differ from the request")
    rows = list(extension.load())
    banks, timing = train(rows)
    reports = {split: assess(rows, banks, split) for split in ("seed", "family", "cohort")}
    output = dict(assets=frozen, modes=MODES, reports=reports, weights=banks["full"], timing=timing)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["distill-80-1-guard"],
                      "seed": reports["seed"]["summary"]["points"], "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
