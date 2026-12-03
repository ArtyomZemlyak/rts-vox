"""Learn to choose forecast width after only the three shared 40-tick scouts."""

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
expanded_fit = import_module("score-contact-followup-early-expanded-fit-v1")
early, long, BASE = expanded_fit.early, expanded_fit.long, expanded_fit.BASE
extension, audit, phases = early.extension, early.audit, early.phases
ASSETS = {"scorer": Path(__file__).resolve(), **{
    "expanded_reader" if name == "scorer" else name: path for name, path in expanded_fit.ASSETS.items()
}}
OUTPUT = "contact-followup-adaptive-width-index.json"
SCHEDULES = ("fixed-160-2", "narrow-40-2", "wide-40-2")
MODES = (*SCHEDULES, "resolved-40-2", "learned-points", "learned-cost")
HARM_COST = 1.5
COST_VALUE = 0.04
ACTION_MARGIN = 0.005


def forecast_ticks(work):
    return sum(work[:3])


def shared_features(root, routes, fixed, width):
    # Every feature is visible after the fixed three scouts and before choosing
    # whether to run any additional branch or advance beyond tick 40.
    r = root["trace"][0]
    root_context = root["telemetry"][0]
    features = [1, width / 6, r[0] / 40, int(extension.resolved(r) == 1), int(extension.resolved(r) == -1),
                *(early.actor.bounded(v, 12) for v in r[2:6]),
                early.actor.bounded(r[6] - r[7], 100), early.actor.bounded(r[-1], 500)]
    slots = sorted((routes[a] for a in fixed), key=lambda arm: -extension.margin(root, arm, 0))
    for arm in slots:
        p = arm["trace"][0]
        status = extension.resolved(p)
        change = arm["telemetry"][0] - root_context
        features.extend((1, p[0] / 40, int(status == 1), int(status == -1),
                         *(early.actor.bounded(p[i] - r[i], 4) for i in range(2, 6)),
                         early.actor.bounded((p[6] - r[6]) - (p[7] - r[7]), 50),
                         early.actor.bounded(extension.margin(root, arm, 0), 250),
                         # Restrict the input to observed readiness, pending fire and movement.
                         *change[[0, 1, 4, 5, 12, 13, 16, 20, 21, 24]]))
    features.extend([0] * ((3 - len(slots)) * 20))
    return np.asarray(features)


def prepare(row):
    root, routes = row["root"], row["routes"]
    fixed = tuple(sorted(a for a in routes if a[0] == 1)[:3])
    ranked = early.screen(root, routes, fixed)
    chosen, ticks = early.forecast(root, routes, fixed, ranked[:2])
    base, wide = row["reference"], row["early"]
    narrow = (chosen, ticks, ranked[:2])
    forecasts = (base, narrow, wide)
    eligible = bool(fixed) and extension.resolved(root["trace"][0]) != 1
    if not eligible:
        assert all(r[0] == BASE for r in forecasts)
    obvious = bool(ranked) and extension.resolved(routes[ranked[0]]["trace"][0]) == 1
    features = shared_features(root, routes, fixed, row["candidates"]) if fixed else None
    y = np.array([(row["points"][r[0]] - row["points"][base[0]]) / 2 for r in forecasts[1:]])
    cost = np.array([(forecast_ticks(r[1]) - forecast_ticks(base[1])) / 160 for r in forecasts[1:]])
    return dict(row, schedules=forecasts, visible=features, difference=y, cost=cost, can_switch=eligible, obvious=obvious)


def train(rows):
    folds = {"full": [True] * len(rows), "broad": [r["dataset"] == "broad" for r in rows]}
    for group in range(4):
        folds[f"broad/{group}"] = [r["dataset"] == "broad"
                                   and (r["cohort"] != "current" or r["seed"] % 4 != group) for r in rows]
    for seed in sorted({r["seed"] for r in rows if r["dataset"] == "ridge"}):
        folds[f"ridge/{seed}"] = [r["seed"] != seed for r in rows]
    keep = [i for i, row in enumerate(rows) if row["can_switch"]]
    x = np.asarray([rows[i]["visible"] for i in keep])
    win = np.asarray([rows[i]["difference"] for i in keep])
    work = np.asarray([rows[i]["cost"] for i in keep])
    w = np.asarray(list(folds.values()))[:, keep]
    penalty = np.eye(x.shape[1]) * 12
    penalty[0, 0] = 4
    targets = [target for i in range(2) for target in (np.maximum(win[:, i], 0), np.maximum(-win[:, i], 0), work[:, i])]
    bank, timing = early.actor.fit.model.forecast.shortlist.fit([(x, w, y, penalty) for y in targets], True)
    return {key: tuple(head[i] for head in bank) for i, key in enumerate(folds)}, dict(
        timing=timing, examples=len(keep), improves=(win > 0).sum(axis=0).tolist(), harms=(win < 0).sum(axis=0).tolist())


def decisions(row, bank):
    if not row["can_switch"]:
        return (0, 0, 0)
    scores = (np.asarray(bank) @ row["visible"] / early.actor.fit.model.forecast.phase.WEIGHT_SCALE).reshape(2, 3)
    value = np.maximum(0, scores[:, 0]) - HARM_COST * np.maximum(0, scores[:, 1])
    chosen = [int(row["obvious"])]
    for unit_cost in (0, COST_VALUE):
        utility = value - unit_cost * scores[:, 2]
        index = int(np.argmax(utility))
        chosen.append(index + 1 if utility[index] > ACTION_MARGIN else 0)
    return tuple(chosen)


def evaluate(row, bank):
    routed = (0, 1, 2, *decisions(row, bank))
    choices = [row["schedules"][i] for i in routed]
    return dict(side=row["side"], outcomes=[row["points"][a] for a, _, _ in choices],
                actions=[a for a, _, _ in choices], work=[w for _, w, _ in choices], chosen=routed)


def assess(rows, banks, fold):
    grouped = {}
    for row in rows:
        key = row["seed"], row["opponent"]
        case = grouped.setdefault(key, {**{k: row[k] for k in phases.KEYS}, "states": []})
        case["states"].append(evaluate(row, banks[fold(row)]))
    cases = list(grouped.values())
    audit.normalize(cases, MODES)
    comparisons = {name: audit.compare(cases, name, MODES[0], MODES) for name in MODES[1:]}
    audit.adjust_holm(comparisons)
    states = [state for case in cases for state in case["states"]]
    return dict(games=len(states), points={name: mean((row["outcomes"][i] + 1) / 2 for row in states)
                                          for i, name in enumerate(MODES)},
                forecast_ticks={name: sum(forecast_ticks(row["work"][i]) for row in states) for i, name in enumerate(MODES)},
                chosen={name: {s: sum(row["chosen"][i] == j for row in states) for j, s in enumerate(SCHEDULES)}
                        for i, name in enumerate(MODES)},
                oracle=mean((max(row["outcomes"][:3]) + 1) / 2 for row in states),
                comparisons=comparisons, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {name: long.paired.digest(path) for name, path in ASSETS.items()}:
        raise ValueError("Frozen adaptive width inputs differ from the request")
    rows = [prepare(row) for row in expanded_fit.load()]
    banks, timing = train(rows)
    broad = [row for row in rows if row["cohort"] == "current"]
    ridge = [row for row in rows if row["dataset"] == "ridge"]
    reports = {"broad_seed": assess(broad, banks, lambda r: f"broad/{r['seed'] % 4}"),
               "ridge_seed": assess(ridge, banks, lambda r: f"ridge/{r['seed']}"),
               "ridge_transfer": assess(ridge, banks, lambda _: "broad")}
    data = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, cost_value=COST_VALUE,
                harm_cost=HARM_COST, action_margin=ACTION_MARGIN,
                weights={"full": banks["full"], "broad": banks["broad"]})
    Path(OUTPUT).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["broad_seed"]["points"]["learned-cost"],
                      "points": {k: v["points"] for k, v in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
