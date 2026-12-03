"""Use short observations of the whole route slate to buy fewer long forecasts."""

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
extension = import_module("score-contact-followup-extension-fit-v1")
fit, long, audit, BASE = extension.fit, extension.long, extension.audit, extension.BASE
ASSETS = {"scorer": Path(__file__).resolve(), **{key: extension.ASSETS[key] for key in ("source", "reader", "features", "solver", "audit")},
          "extension": extension.ASSETS["scorer"]}
OUTPUT = "contact-followup-progressive-index.json"
SCHEDULES = [(i, n) for i in (1, 2) for n in (1, 2)]
ARMS = [(learned, index, slots) for index, slots in SCHEDULES for learned in (False, True)]
MODES = ("fixed-80", "all-three-320", *(f"{'learned' if learned else 'fixed'}-{long.SAMPLES[i]}-{n}"
                                       for learned, i, n in ARMS))


def vectors(root, route, index):
    a, b = root["trace"][index], route["trace"][index]
    r, x = root["telemetry"][index], route["telemetry"][index]
    previous = extension.margin(root, route, index - 1)
    change = np.clip((extension.margin(root, route, index) - previous) / 250, -1, 1)
    return np.array([1, *np.asarray(route["static"]) / fit.model.SCALE, *fit.old_fit.observation(a, b), *(x - r), change])


def eligible(root, route, index):
    return extension.resolved(root["trace"][index]) != 1 and extension.resolved(route["trace"][index]) != -1


def train(rows):
    folds = {"full": [True] * len(rows)}
    for i in range(4):
        folds[f"seed/{i}"] = [r["cohort"] == "recorded" or r["seed"] % 4 != i for r in rows]
    for name in sorted({r["family"] for r in rows}):
        folds[f"family/{name}"] = [r["family"] != name for r in rows]
    folds["cohort/recorded"] = [r["cohort"] == "recorded" for r in rows]
    samples = [(i, row["root"], route, (row["points"][a] - row["points"][BASE]) / 2
                if extension.late_gate(row["root"], route) else 0,
                (1.0 if row["cohort"] == "current" else 0.6) / len(row["routes"]))
               for i, row in enumerate(rows) for a, route in row["routes"].items()]
    owners, roots, routes, delta, mass = zip(*samples, strict=True)
    delta = np.asarray(delta)
    weights = np.asarray(list(folds.values()))[:, owners] * mass
    batches = []
    for index in (1, 2):
        w = weights * [eligible(root, route, index) for root, route in zip(roots, routes, strict=True)]
        x = np.asarray([vectors(root, route, index) for root, route in zip(roots, routes, strict=True)])
        penalty = np.eye(x.shape[1]) * 8
        penalty[0, 0] = 2
        batches.extend((x, w, target, penalty) for target in (np.maximum(delta, 0), np.maximum(-delta, 0)))
    bank, timing = fit.model.forecast.shortlist.fit(batches, True)
    return {key: tuple(head[i] for head in bank) for i, key in enumerate(folds)}, timing


def pick(root, routes, final):
    accepted = {a: extension.margin(root, routes[a], 3) for a in final if extension.late_gate(root, routes[a])}
    return min(accepted, key=lambda a: (-accepted[a], a), default=BASE)


def decide(row, index, slots, bank, learned):
    root, routes = row["root"], row["routes"]
    if not routes:
        return BASE, [0] * 5, []
    root_frame = root["trace"][index]
    if extension.resolved(root_frame) == 1:
        return BASE, [root_frame[0], 0, 0, 0, 0], []
    scores = {}
    offset = 2 * (index - 1)
    for action, route in routes.items():
        if eligible(root, route, index):
            gain = extension.margin(root, route, index)
            rank = fit.risk(vectors(root, route, index), bank[offset:offset + 2]) if learned else gain
            scores[action] = (extension.resolved(route["trace"][index]) == 1, rank, gain)
    selected = sorted(scores, key=lambda a: (*(-v for v in scores[a]), a))[:slots]
    work = [root["trace"][3 if selected else index][0], 0,
            sum(route["trace"][3 if a in selected else index][0] for a, route in routes.items()), 0, len(routes)]
    assert sum(work[:3]) <= (slots + 1) * 320 + (len(routes) - min(slots, len(routes))) * long.SAMPLES[index]
    return pick(root, routes, selected), work, selected


def evaluate(row, bank):
    root, routes = row["root"], row["routes"]
    base = [row["ticks80"][0], 0, row["ticks80"][1], 0, int(bool(routes))]
    wide = [root["trace"][3][0], 0, sum(r["trace"][3][0] for r in routes.values()), 0, len(routes)] if routes else [0] * 5
    trials = [(row["fast"], base, [row["first"]] if routes else []), (pick(root, routes, routes), wide, sorted(routes))]
    trials.extend(decide(row, i, n, bank, learned) for learned, i, n in ARMS)
    return dict(side=row["side"], outcomes=[row["points"][a] for a, _, _ in trials], actions=[a for a, _, _ in trials],
                work=[ticks for _, ticks, _ in trials], finalist=[keys for _, _, keys in trials])


def assess(rows, banks, split):
    cases = {}
    for row in rows:
        if row["cohort"] != "current":
            continue
        group = {"cohort": "recorded", "family": row["family"], "seed": row["seed"] % 4}[split]
        case = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in long.phases.KEYS}, "states": []})
        case["states"].append(evaluate(row, banks[f"{split}/{group}"]))
    cases = list(cases.values())
    audit.normalize(cases, MODES)
    comparisons = {name: audit.compare(cases, name, "fixed-80", MODES) for name in MODES[1:]}
    audit.adjust_holm(comparisons)
    states = [r for case in cases for r in case["states"]]
    return dict(summary=dict(points={name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)},
                             ticks={name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)},
                             comparisons=comparisons),
                family={key: {name: audit.compare(group, name, "fixed-80", MODES)["points"][name] for name in MODES}
                        for key, group in audit.grouped(cases, ("family",)).items()}, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen progressive follow-up inputs differ from the request")
    rows = list(extension.load())
    banks, timing = train(rows)
    reports = {split: assess(rows, banks, split) for split in ("seed", "family", "cohort")}
    output = dict(assets=frozen, modes=MODES, reports=reports, weights=banks["full"], timing=timing)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["learned-80-2"],
                      "seed": reports["seed"]["summary"]["points"], "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
