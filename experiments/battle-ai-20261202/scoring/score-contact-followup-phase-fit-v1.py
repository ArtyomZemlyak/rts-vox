"""Fit the benefit of a second route at a fixed two-branch, 80-tick budget."""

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
phases = import_module("score-contact-followup-phases-v1")
old_fit = import_module("score-contact-followup-horizon-fit-v1")
ph, model, audit = phases.horizons, phases.model, phases.horizons.audit
BASE = phases.BASE
SOURCE = phases.LAB / "runs/rts-vox-followup-phases-v1/nodes/node_0" / phases.OUTPUT
PRIOR = ph.current.followup.PRIOR
ASSETS = {"scorer": Path(__file__).resolve(), "phases": Path(phases.__file__).resolve(), "source": SOURCE,
          "observation": Path(old_fit.__file__).resolve(), "solver": Path(model.forecast.shortlist.__file__).resolve(),
          "audit": Path(audit.__file__).resolve(), "prior": PRIOR}
OUTPUT = "contact-followup-phase-fit-index.json"
MODES = ("continue", "fixed-80", "prior-80", "learned-80", "state-80", "phase-80", "learned-phase-80")
MARGIN = 0.035
HARM_COST = 1.5
EXCHANGE_LIMITS = (4, 4, 80, 80, 8, 8, 8, 8, 1024, 1024, 8, 8)
MANEUVER_LIMITS = (4, 4, 512, 4, 4, 512, 32, 4) * 2


def decode(row):
    features = model.forecast.interactions.expand(json.loads(row["features"]) + json.loads(row["context"]))
    trace = json.loads(row["preview_trace"])
    exchange, maneuver = (json.loads(row[name]) for name in ("exchange", "maneuver"))
    telemetry = [np.array([min(1.0, value / cap) for vector, caps in ((e, EXCHANGE_LIMITS), (m, MANEUVER_LIMITS))
                           for value, cap in zip(vector, caps, strict=True)])
                 for e, m in zip(exchange, maneuver, strict=True)]
    return dict(static=features, trace=trace, telemetry=telemetry)


def input_vectors(root, branch):
    static = np.concatenate(([1], np.asarray(branch["static"]) / model.SCALE))
    r40, r80 = root["trace"]
    b40, b80 = branch["trace"]
    r_first, r_last = root["telemetry"]
    b_first, b_last = branch["telemetry"]
    earlier_gap, recent_gap = b_first - r_first, b_last - r_last
    state = np.array([*static, *old_fit.observation(r80, b80)])
    dynamics = np.array([*state, *old_fit.observation(r40, b40), *r_last, *recent_gap, *(recent_gap - earlier_gap)])
    return static, state, dynamics


def observe(table):
    observations = {a: decode(row) for a, row in table.items()}
    root = observations[BASE]
    routes = {a: dict(data, inputs=input_vectors(root, data)) for a, data in observations.items() if a != BASE}
    return dict(root=root, routes=routes)


def build(side, table, labels):
    assert set(table) == set(labels)
    for action, row in table.items():
        phases.verify(row, labels[action])
    return dict(side=side, points={a: int(row["win"]) for a, row in labels.items()}, **observe(table))


def load():
    cases = json.loads(SOURCE.read_bytes())["cases"]
    rows = []
    for case in cases:
        old, new = Path(case["original"]), SOURCE.parent / case["table"]
        assert [model.paired.digest(p) for p in (old, new)] == [case["original_sha256"], case["sha256"]]
        observations = ph.load_table(new)
        labels = phases.requested(ph.load_table(old))
        for side in phases.SIDES:
            rows.append(dict(**{k: case[k] for k in (*phases.KEYS, "cohort")}, **build(side, observations[side], labels[side])))
    return rows


def exact(row, action):
    if action == BASE:
        return 0
    root, branch = row["root"]["trace"][1], row["routes"][action]["trace"][1]
    resolved_root, resolved_branch = min(root[4:6]) == 0, min(branch[4:6]) == 0
    if resolved_root and resolved_branch:
        return (branch[1] - root[1]) / 2
    if (resolved_root and root[1] == 1) or (resolved_branch and branch[1] == -1):
        return 0
    return None


def train(rows):
    seeds = sorted({row["seed"] % 4 for row in rows if row["cohort"] == "current"})
    families = sorted({row["family"] for row in rows})
    folds = {"full": [True] * len(rows), "cohort/recorded": [row["cohort"] == "recorded" for row in rows],
             **{f"seed/{i}": [row["cohort"] == "recorded" or row["seed"] % 4 != i for row in rows] for i in seeds},
             **{f"family/{name}": [row["family"] != name for row in rows] for name in families}}
    data = [(i, route["inputs"], (row["points"][action] - row["points"][BASE]) / 2, exact(row, action) is None,
             (1.0 if row["cohort"] == "current" else 0.6) / len(row["routes"]))
            for i, row in enumerate(rows) for action, route in row["routes"].items()]
    owners, inputs, outcome, uncertain, masses = zip(*data, strict=True)
    weight = np.asarray(list(folds.values()))[:, owners] * masses
    y = np.asarray(outcome)
    batches = []
    for i, penalty in enumerate((6, 6, 8)):
        x = np.asarray([vector[i] for vector in inputs])
        regularization = np.eye(x.shape[1]) * penalty
        regularization[0, 0] = 2
        fit_weight = weight if i == 0 else weight * uncertain
        batches.extend((x, fit_weight, target, regularization) for target in (np.maximum(y, 0), np.maximum(-y, 0)))
    trained, timing = model.forecast.shortlist.fit(batches, True)
    banks = {name: [head[fold] for head in trained]
             for fold, name in enumerate(folds)}
    return banks, dict(timing, routes=len(y), improved=int((y > 0).sum()), harmed=int((y < 0).sum()),
                       uncertain=sum(uncertain), uncertain_improved=int(((y > 0) & uncertain).sum()))


def risk(vector, heads):
    weights = np.asarray(heads)
    gain, harm = np.maximum(0, weights @ vector) / model.forecast.phase.WEIGHT_SCALE
    return float(gain - HARM_COST * harm)


def nominate(row, bank, prior):
    fixed = min(row["routes"], default=BASE)
    frozen = min(row["routes"], key=lambda a: (-model.value(row["routes"][a]["static"], prior), a), default=BASE)
    learned = min(row["routes"], key=lambda a: (-risk(row["routes"][a]["inputs"][0], bank[:2]), a), default=BASE)
    return fixed, frozen, learned


def decide(row, action, bank, variant):
    if action == BASE:
        return BASE
    if variant == 0:
        root, branch = row["root"]["trace"][1], row["routes"][action]["trace"][1]
        accepted = round(branch[-1] - root[-1], 6) >= ph.MARGIN
    else:
        value = exact(row, action)
        if value is None:
            value = risk(row["routes"][action]["inputs"][variant], bank[2 * variant:2 * variant + 2])
        accepted = value >= MARGIN
    return action if accepted else BASE


def choose(row, nominees, bank):
    fixed, frozen, learned = nominees
    candidates = (BASE, fixed, frozen, learned, frozen, frozen, learned)
    actions = [decide(row, a, bank, variant) for a, variant in zip(candidates, (0, 0, 0, 0, 1, 2, 2), strict=True)]
    work = [[row["root"]["trace"][1][0], 0, row["routes"][a]["trace"][1][0], 0, 1]
            if a != BASE else [0] * 5 for a in candidates]
    return candidates, actions, work


def evaluate(row, bank, prior):
    candidates, actions, work = choose(row, nominate(row, bank, prior), bank)
    points = row["points"]
    return dict(side=row["side"], outcomes=[points[a] for a in actions], work=work, nominated=candidates, actions=actions,
                oracle=max(points.values()), offered=[max(points[BASE], points[a]) for a in candidates])


def summarize(cases):
    states = [state for case in cases for state in case["states"]]
    comparisons = {name: audit.compare(cases, name, "prior-80", MODES) for name in MODES if name != "prior-80"}
    audit.adjust_holm({name: comparisons[name] for name in MODES[3:]})
    return dict(games=len(states), oracle=mean((state["oracle"] + 1) / 2 for state in states),
                points={name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)},
                offered_oracle={name: mean((row["offered"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)},
                comparisons=comparisons)


def aggregate(rows, banks, prior, split):
    cases = {}
    for row in rows:
        if row["cohort"] != "current":
            continue
        group = {"cohort": "recorded", "family": row["family"], "seed": row["seed"] % 4}[split]
        case = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in phases.KEYS}, "states": []})
        case["states"].append(evaluate(row, banks[f"{split}/{group}"], prior))
    cases = list(cases.values())
    audit.normalize(cases, MODES)
    return dict(summary=summarize(cases), family={name: summarize(group) for name, group in audit.grouped(cases, ("family",)).items()},
                cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen second-route fit assets differ from the request")
    prior = list(map(int, PRIOR.read_text(encoding="ascii").strip().split(",")))
    rows = load()
    banks, timing = train(rows)
    reports = {split: aggregate(rows, banks, prior, split) for split in ("seed", "family", "cohort")}
    output = dict(assets=frozen, rows=len(rows), margin=MARGIN, harm_cost=HARM_COST, modes=MODES,
                  weights=banks["full"], timing=timing, reports=reports)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["phase-80"],
                      "points": {name: report["summary"]["points"] for name, report in reports.items()}, "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
