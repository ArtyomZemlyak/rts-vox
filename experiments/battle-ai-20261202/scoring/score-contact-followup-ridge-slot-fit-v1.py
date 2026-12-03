"""Fit the third slot to counterfactual Ridge slate outcomes."""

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
slate = import_module("score-contact-followup-slate-fit-v1")
slot = import_module("score-contact-followup-menu-fit-v1")
ridge, expanded, model, audit, BASE = slate.ridge, slate.expanded, slate.model, slate.audit, slate.BASE
LAB = slate.LAB
SOURCE = LAB / "runs/rts-vox-followup-ridge-menu-v1/nodes/node_0" / ridge.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "historical": slot.SOURCE,
          "features": Path(slot.__file__).resolve(), "reader": Path(ridge.__file__).resolve(),
          "prior": expanded.PRIOR, "solver": slate.ASSETS["solver"], "audit": slate.ASSETS["audit"]}
OUTPUT = "contact-followup-ridge-slot-fit-index.json"
MODES = ("fixed-160-2", "prior-slot", "ridge-net", "ridge-risk", "ridge-preference")
MARGINS = (0.025, 0.025, 0.04)


def nominations(menu, fixed, prior):
    fixed = tuple(fixed)
    if len(fixed) != 3:
        return {}, {}
    outside = sorted(set(menu) - {BASE, *fixed})
    features = slot.vectors(menu, fixed, {a: a for a in outside}, prior)
    ordinary = {a: expanded.static_features(row) for a, row in menu.items() if a[0] in (0, 1, 2)}
    supports = {a: expanded.prior_score(a, ordinary, prior) for a in outside}
    return features, supports


def evaluate_slate(root, routes, fixed, action):
    return ridge.choose(root, routes, (*fixed[:2], action) if action is not None else fixed)


def read_native(prior):
    data = json.loads(SOURCE.read_bytes())
    for case in data["cases"]:
        tables = slate.long.read_verified(SOURCE.parent / case["table"], case["sha256"])
        for state in case["states"]:
            side = state["side"]
            menu = tables[side]
            root, routes = ridge.decode(menu)
            fixed = tuple(map(tuple, state["fixed"]))
            features, supports = nominations(menu, fixed, prior)
            choices = {a: evaluate_slate(root, routes, fixed, a) for a in (None, *features)}
            points = {a: int(row["win"]) for a, row in menu.items()}
            assert choices[None][0] == tuple(state["action"]) and points[choices[None][0]] == state["baseline"]
            yield dict(**{k: case[k] for k in expanded.phases.KEYS}, cohort="ridge", side=side,
                       features=features, supports=supports, choices=choices, points=points)


def read_historical(prior):
    for record in slot.load(prior):
        baseline = record["baseline"]
        options = record["options"]
        features = {tuple(row["added"]): record["features"][name] for name, row in options.items()}
        values = {tuple(row["added"]): row["outcome"] for row in options.values()}
        yield dict(seed=record["seed"], cohort="history", features=features, values=values, baseline=baseline["outcome"])


def targets(row):
    if row["cohort"] == "history":
        return {key: (value - row["baseline"]) / 2 for key, value in row["values"].items()}
    baseline = row["points"][row["choices"][None][0]]
    return {key: (row["points"][row["choices"][key][0]] - baseline) / 2 for key in row["features"]}


def train(rows):
    folds = {"full": [True] * len(rows), "history": [r["cohort"] == "history" for r in rows]}
    for seed in sorted({r["seed"] for r in rows if r["cohort"] == "ridge"}):
        folds[f"ridge/{seed}"] = [r["cohort"] == "history" or r["seed"] != seed for r in rows]
    samples, pairs = [], []
    for i, row in enumerate(rows):
        features = row["features"]
        if not features:
            continue
        outcome = targets(row)
        weight = 1.0 if row["cohort"] == "ridge" else 0.6
        for action, score in outcome.items():
            samples.append((i, features[action], score, weight / len(features)))
        # A zero vector stands for retaining the fixed shortlist.
        candidates = [(features[action], value) for action, value in outcome.items()]
        candidates.append((np.zeros(len(next(iter(features.values())))), 0.0))
        ordered = [(x - y, a - b) for (x, a), (y, b) in combinations(candidates, 2) if a != b]
        for delta, score in ordered:
            pairs.append((i, delta, score, weight / len(ordered)))

    def batch(rows, penalty):
        owners, x, y, mass = zip(*rows, strict=True)
        x, y = np.asarray(x), np.asarray(y)
        w = np.asarray(list(folds.values()))[:, owners] * mass
        return x, w, y, np.eye(x.shape[1]) * penalty

    x, w, y, reg = batch(samples, 12)
    banks, timing = model.forecast.shortlist.fit([(x, w, target, reg) for target in (y, np.maximum(0, y), np.maximum(0, -y))]
                                                + [batch(pairs, 18)], True)
    return {key: tuple(head[i] for head in banks) for i, key in enumerate(folds)}, dict(
        timing, examples=len(y), improved=int((y > 0).sum()), harmed=int((y < 0).sum()), preference_pairs=len(pairs))


def select(features, supports, bank):
    if not features:
        return (None,) * len(MODES)
    prior = min(supports, key=lambda a: (-supports[a], a))
    actions = sorted(features)
    values = np.asarray([features[a] for a in actions]) @ np.asarray(bank).T / model.forecast.phase.WEIGHT_SCALE
    columns = (values[:, 0], np.maximum(0, values[:, 1]) - 1.5 * np.maximum(0, values[:, 2]), values[:, 3])
    selected = [None, prior]
    for scores, margin in zip(columns, MARGINS, strict=True):
        item = int(np.argmax(scores))
        selected.append(actions[item] if scores[item] >= margin else None)
    return tuple(selected)


def evaluate(row, bank):
    replacements = select(row["features"], row["supports"], bank)
    played = [row["choices"][a] for a in replacements]
    return dict(side=row["side"], outcomes=[row["points"][a] for a, _, _ in played],
                work=[w for _, w, _ in played], actions=[a for a, _, _ in played], replacements=replacements)


def summarize(cases):
    audit.normalize(cases, MODES)
    states = [r for case in cases for r in case["states"]]
    comparisons = {name: audit.compare(cases, name, MODES[0], MODES) for name in MODES[1:]}
    audit.adjust_holm(comparisons)
    return dict(points={name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)},
                ticks={name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)},
                activated={name: sum(r["replacements"][i] is not None for r in states) for i, name in enumerate(MODES)},
                comparisons=comparisons)


def assess(rows, banks, scope):
    cases = {}
    for row in rows:
        key = "history" if scope == "history" else f"ridge/{row['seed']}"
        case = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in expanded.phases.KEYS}, "states": []})
        case["states"].append(evaluate(row, banks[key]))
    configs = list(cases.values())
    return dict(summary=summarize(configs), cases=configs)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: slate.long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen Ridge slot-training inputs differ from the request")
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    recent = list(read_native(prior))
    history = list(read_historical(prior))
    assert not {c["seed"] for c in recent} & {c["seed"] for c in history}
    bank, timing = train([*history, *recent])
    reports = {key: assess(recent, bank, key) for key in ("seed", "history")}
    output = dict(assets=frozen, modes=MODES, reports=reports, weights=bank["full"], timing=timing, margins=MARGINS)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["ridge-preference"],
                      "seed": reports["seed"]["summary"]["points"], "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
