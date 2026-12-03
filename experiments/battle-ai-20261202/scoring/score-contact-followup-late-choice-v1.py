"""Fit the choice between already forecast RTS route and target orders at equal work."""

import json
import os
import sys
from collections import Counter
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
actor = import_module("score-contact-followup-actor-fit-v1")
progressive, extension, audit, BASE = actor.progressive, actor.extension, actor.audit, actor.BASE
ASSETS = {**actor.ASSETS, "scorer": Path(__file__).resolve(), "actor_fit": actor.ASSETS["scorer"],
          "observation": Path(actor.fit.old_fit.__file__).resolve()}
OUTPUT = "contact-followup-late-choice-index.json"
MODES = ("fixed-320", "trajectory-320", "trajectory-actors-320", "slate-oracle")
FORECAST_INDEX = 3
MARGIN = 0.12


def frame_vector(frame):
    elapsed, _, own_alive, opp_alive, own_armed, opp_armed, own_damage, opp_damage, score = frame
    return [elapsed / 320, own_alive / 8, opp_alive / 8, own_armed / 8, opp_armed / 8,
            own_damage, opp_damage, actor.bounded(score, 600)]


def prepare(row):
    incumbent, work, finalists = progressive.decide(row, 2, 2, (), False)
    if not finalists:
        return dict(row=row, incumbent=incumbent, work=work, finalists=[], known={}, features={})
    root = row["root"]
    branches = {BASE: root, **row["routes"]}
    features, known = {}, {}
    for action, branch in branches.items():
        trace = branch["trace"]
        end = extension.resolved(trace[FORECAST_INDEX])
        if end is not None:
            assert end == row["points"][action]
            known[action] = end
            continue
        route = np.asarray([
            1, *(int(action[0] == k) for k in range(5)),
            *(x for frame in trace for x in frame_vector(frame)),
            *(actor.bounded(extension.margin(root, branch, i), 300) for i in range(len(trace))),
        ])
        actors = row["actors"].get(action, np.zeros(3 * actor.ACTOR_FEATURES))
        features[action] = route, np.concatenate((route, actors))
    return dict(row=row, incumbent=incumbent, work=work, finalists=finalists, known=known, features=features)


def train(rows):
    broad = [r["row"] for r in rows]
    folds = {"frozen-broad": [r["dataset"] == "broad" for r in broad]}
    folds.update({f"seed/{g}": [r["dataset"] == "broad" and r["seed"] % 4 != g for r in broad] for g in range(4)})
    for family in sorted({r["family"] for r in broad}):
        folds[f"family/{family}"] = [r["dataset"] == "broad" and r["family"] != family for r in broad]
    scopes = [(r["seed"], r["opponent"], r["side"]) for r in broad]
    repetitions = Counter(scopes)
    records = [(i, f, case["row"]["points"][a], 1 / (len(case["features"]) * repetitions[scopes[i]]))
               for i, case in enumerate(rows) if case["row"]["dataset"] == "broad"
               for a, f in case["features"].items()]
    owners, features, values, mass = zip(*records, strict=True)
    weights = np.asarray(list(folds.values()))[:, owners] * mass
    y = np.asarray(values)
    batches = []
    for i in range(2):
        x = np.asarray([point[i] for point in features])
        penalty = np.eye(x.shape[1]) * 6
        penalty[0, 0] = 2
        batches.extend((x, weights, target, penalty) for target in ((y == 1).astype(float), (y == -1).astype(float)))
    bank, timing = actor.fit.model.forecast.shortlist.fit(batches, True)
    return {key: tuple(head[i] for head in bank) for i, key in enumerate(folds)}, dict(timing, examples=len(y))


def rank(case, mode, weights):
    incumbent = case["incumbent"]
    finalists, known = case["finalists"], case["known"]
    if not finalists or known.get(incumbent) == 1:
        return incumbent
    candidates = (BASE, *finalists)
    certain_wins = [a for a in candidates if known.get(a) == 1]
    if certain_wins:
        return min(certain_wins)
    scale = actor.fit.model.forecast.phase.WEIGHT_SCALE
    points = {}
    for a in candidates:
        if a in known:
            points[a] = (known[a] + 1) / 2
        else:
            vector = case["features"][a][mode]
            win, loss = np.clip(np.asarray(weights) @ vector / scale, 0, 1)
            points[a] = float((1 + win - loss) / 2)
    candidate = min(candidates, key=lambda a: (-points[a], a != incumbent, a))
    return candidate if points[candidate] - points[incumbent] >= MARGIN else incumbent


def compare(rows, bank, fold):
    cases = {}
    selected_kinds = {mode: Counter() for mode in MODES}
    for entry in rows:
        row = entry["row"]
        weights = bank[fold(row)]
        incumbent = entry["incumbent"]
        choice = [incumbent, rank(entry, 0, weights[:2]), rank(entry, 1, weights[2:]),
                  max((BASE, *entry["finalists"]), key=lambda a: (row["points"][a], a == incumbent))]
        for mode, a in zip(MODES, choice, strict=True):
            selected_kinds[mode][a[0]] += 1
        scope = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in actor.replay.phases.KEYS},
                                                                 "states": []})
        scope["states"].append(dict(side=row["side"], outcomes=[row["points"][a] for a in choice],
                                    actions=choice, work=[entry["work"]] * len(MODES)))
    cases = list(cases.values())
    audit.normalize(cases, MODES)
    stats = {mode: audit.compare(cases, mode, MODES[0], MODES) for mode in MODES[1:3]}
    audit.adjust_holm(stats)
    points = {mode: mean((row["outcomes"][i] + 1) / 2 for c in cases for row in c["states"])
              for i, mode in enumerate(MODES)}
    return dict(points=points, comparisons=stats, order_kinds=selected_kinds, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: actor.long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late forecast inputs differ from the request")
    rows = [prepare(row) for row in actor.read_states()]
    broad = [row for row in rows if row["row"]["dataset"] == "broad"]
    current = [row for row in broad if row["row"]["cohort"] == "current"]
    ridge = [row for row in rows if row["row"]["dataset"] == "ridge"]
    assert len(broad) == 160 and len(current) == 80 and len(ridge) == 32
    assert {r["row"]["seed"] for r in broad}.isdisjoint(r["row"]["seed"] for r in ridge)
    weights, timing = train(rows)
    reports = {"seed": compare(current, weights, lambda row: f"seed/{row['seed'] % 4}"),
               "family": compare(current, weights, lambda row: f"family/{row['family']}"),
               "ridge": compare(ridge, weights, lambda _: "frozen-broad")}
    result = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, margin=MARGIN,
                  weights=weights["frozen-broad"])
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["ridge"]["points"]["trajectory-320"],
                      "points": {key: r["points"] for key, r in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
