"""Fit complete three-order slates to the result of the two-finalist forecast."""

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
ridge = import_module("score-contact-followup-ridge-menu-v1")
expanded, long, BASE = ridge.expanded, ridge.long, ridge.BASE
fit, audit, model = expanded.extension.fit, expanded.extension.audit, expanded.model
LAB = long.LAB
SOURCE = LAB / "runs/rts-vox-followup-menu-expansion-v1/nodes/node_0" / expanded.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": Path(ridge.__file__).resolve(),
          "selection": expanded.ASSETS["selection"], "features": expanded.ASSETS["scorer"],
          "solver": Path(model.forecast.shortlist.__file__).resolve(), "prior": expanded.PRIOR,
          "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-followup-slate-fit-index.json"
MODES = ("fixed-160-2", "prior-160-2", "paired-slot", "slate-net", "slate-risk", "slate-anchor")
THRESHOLD = 0.035
HARM_COST = 1.5


def atoms(action):
    kind, left, right = action
    if kind == 4:
        return {(1, left), (1, right)}
    if kind == 2:
        return {(0, left), (1, right)}
    return {(0, left) if kind == 0 else (1, right)}


def geometry(menu, actions, prior):
    ordinary = {a: np.asarray(expanded.static_features(row)) / model.SCALE
                for a, row in menu.items() if a[0] in (0, 1, 2)}
    prior = np.asarray(prior) / model.forecast.phase.WEIGHT_SCALE
    vectors = {}
    support = {}
    for action in actions:
        parts = np.asarray([ordinary[a] for a in expanded.components(action)])
        average = parts.mean(axis=0)
        spread = np.ptp(parts, axis=0)
        count = [int(action[0] == k) for k in expanded.KINDS]
        support[action] = float(average @ prior)
        vectors[action] = np.concatenate((count, average, spread, [support[action]]))
    return vectors, support


def slate_features(slate, vectors):
    matrix = np.asarray([vectors[a] for a in slate])
    total = sum(len(atoms(a)) for a in slate)
    unique = len(set().union(*(atoms(a) for a in slate)))
    return np.concatenate(([unique / 6, (total - unique) / 6], matrix.mean(axis=0), np.ptp(matrix, axis=0)))


def plan_features(menu, actions, fixed, prior):
    actions = tuple(sorted(actions))
    fixed = tuple(sorted(map(tuple, fixed)))
    if not fixed:
        return {}, {}, fixed
    vectors, support = geometry(menu, actions, prior)
    alternatives = [slate for slate in combinations(actions, len(fixed)) if slate != fixed]
    if not alternatives:
        return {}, support, fixed
    anchor = slate_features(fixed, vectors)
    first_kind = json.loads(menu[BASE]["first_action"])[0]
    context = [1, *(int(first_kind == k) for k in range(5))]
    matrix = np.asarray([[vectors[a] for a in slate] for slate in alternatives])
    footprints = {a: atoms(a) for a in actions}
    coverage = []
    for slate in alternatives:
        total = sum(len(footprints[a]) for a in slate)
        unique = len(set().union(*(footprints[a] for a in slate)))
        coverage.append((unique / 6, (total - unique) / 6))
    features = np.column_stack((coverage, matrix.mean(axis=1), np.ptp(matrix, axis=1))) - anchor
    changes = {slate: np.concatenate((context, feature)) for slate, feature in zip(alternatives, features, strict=True)}
    return changes, support, fixed


def snapshots(rows):
    data = {a: {"trace": json.loads(row["preview_trace"])} for a, row in rows.items()}
    return data.pop(BASE), data


def choices(row, bank=None):
    fixed = row["fixed"]
    if not fixed:
        return (fixed,) * len(MODES)
    support, features = row["support"], row["features"]
    prior_slate = tuple(sorted(sorted(support, key=lambda a: (-support[a], a))[:len(fixed)]))
    pair = min((a for a in support if a[0] == 4), key=lambda a: (-support[a], a), default=None)
    pair_slate = tuple(sorted((*fixed[:-1], pair))) if pair is not None and len(fixed) == 3 else fixed
    if bank is None:
        return fixed, prior_slate, pair_slate, fixed, fixed, fixed

    def pick(values):
        slate = min(values, key=lambda key: (-values[key], key), default=fixed)
        return slate if values.get(slate, 0) >= THRESHOLD else fixed

    net, risk = {}, {}
    weights = np.asarray(bank)
    for slate, vector in features.items():
        gain, positive, negative = weights @ vector / model.forecast.phase.WEIGHT_SCALE
        net[slate] = float(gain)
        risk[slate] = float(max(0, positive) - HARM_COST * max(0, negative))
    return fixed, prior_slate, pair_slate, pick(net), pick(risk), pick({key: score for key, score in risk.items() if fixed[0] in key})


def make_row(menu, root, routes, fixed, points, prior):
    features, support, fixed = plan_features(menu, routes, fixed, prior)
    plans = {
        slate: ridge.choose(root, routes, slate)
        for slate in (fixed, *features)
    }
    return dict(points=points, fixed=fixed, features=features, support=support, plans=plans)


def load(prior):
    for case in json.loads(SOURCE.read_bytes())["cases"]:
        full = long.read_verified(Path(case["original"]), case["original_sha256"])
        baseline = long.read_verified(expanded.SOURCE.parent / case["table"], case["sha256"])
        extra = {}
        for name, digest in case["new_table"].items():
            extra = long.read_verified(SOURCE.parent / name, digest)
        for side in expanded.phases.SIDES:
            data = {**baseline[side], **extra.get(side, {})}
            root, routes = snapshots(data)
            states = [r for r in case["states"] if r["side"] == side]
            state, = states
            points = {action: int(row["win"]) for action, row in full[side].items()}
            row = make_row(full[side], root, routes, state["fixed"], points, prior)
            assert row["plans"][row["fixed"]][0] == tuple(state["baseline"]["action"])
            assert points[row["plans"][row["fixed"]][0]] == state["baseline"]["outcome"]
            yield dict(**{k: case[k] for k in (*expanded.phases.KEYS, "cohort")}, side=side, **row)


def train(rows):
    folds = {"full": [True] * len(rows), "cohort/recorded": [r["cohort"] == "recorded" for r in rows]}
    folds.update({f"seed/{i}": [r["cohort"] == "recorded" or r["seed"] % 4 != i for r in rows] for i in range(4)})
    for family in sorted({r["family"] for r in rows}):
        folds[f"family/{family}"] = [r["family"] != family for r in rows]
    data = []
    for i, row in enumerate(rows):
        if not row["features"]:
            continue
        original = row["points"][row["plans"][row["fixed"]][0]]
        mass = (1 if row["cohort"] == "current" else 0.6) / len(row["features"])
        for slate, feature in row["features"].items():
            delta = (row["points"][row["plans"][slate][0]] - original) / 2
            data.append((i, feature, delta, mass))
    owners, inputs, delta, mass = zip(*data, strict=True)
    x, y = np.asarray(inputs), np.asarray(delta)
    weights = np.asarray(list(folds.values()))[:, owners] * mass
    penalty = np.eye(x.shape[1]) * 12
    penalty[0, 0] = 4
    banks, timing = model.forecast.shortlist.fit([(x, weights, v, penalty) for v in (y, np.maximum(0, y), np.maximum(0, -y))], True)
    return {key: tuple(head[i] for head in banks) for i, key in enumerate(folds)}, dict(
        timing, examples=len(y), improved=int((y > 0).sum()), harmed=int((y < 0).sum()))


def evaluate(row, bank):
    slates = choices(row, bank)
    results = [row["plans"][slate] for slate in slates]
    return dict(side=row["side"], outcomes=[row["points"][a] for a, _, _ in results], slates=slates,
                actions=[a for a, _, _ in results], work=[w for _, w, _ in results],
                oracle=max(row["points"][a] for a, _, _ in row["plans"].values()))


def summarize(cases):
    audit.normalize(cases, MODES)
    rows = [r for case in cases for r in case["states"]]
    comparisons = {name: audit.compare(cases, name, MODES[0], MODES) for name in MODES[1:]}
    audit.adjust_holm(comparisons)
    return dict(points={name: mean((r["outcomes"][i] + 1) / 2 for r in rows) for i, name in enumerate(MODES)},
                ticks={name: sum(sum(r["work"][i][:3]) for r in rows) for i, name in enumerate(MODES)},
                changed={name: sum(r["slates"][i] != r["slates"][0] for r in rows) for i, name in enumerate(MODES)},
                oracle=mean((r["oracle"] + 1) / 2 for r in rows), comparisons=comparisons)


def assess(rows, banks, split):
    cases = {}
    for row in rows:
        if row["cohort"] != "current":
            continue
        group = {"cohort": "recorded", "family": row["family"], "seed": row["seed"] % 4}[split]
        case = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in expanded.phases.KEYS}, "states": []})
        case["states"].append(evaluate(row, banks[f"{split}/{group}"]))
    configs = list(cases.values())
    return dict(summary=summarize(configs), cases=configs)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen slate-training inputs differ from the request")
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    rows = list(load(prior))
    bank, timing = train(rows)
    reports = {split: assess(rows, bank, split) for split in ("seed", "family", "cohort")}
    output = dict(assets=frozen, modes=MODES, reports=reports, weights=bank["full"],
                  threshold=THRESHOLD, harm_cost=HARM_COST, timing=timing)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["slate-risk"],
                      "seed": reports["seed"]["summary"]["points"], "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
