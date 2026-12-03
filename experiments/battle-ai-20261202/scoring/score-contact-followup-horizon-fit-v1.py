"""Fit equal-budget second-order gates using matched trajectories and actual outcomes."""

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
horizons = import_module("score-contact-followup-horizon-v1")
model, audit = horizons.model, horizons.audit
LAB, BASE = horizons.LAB, horizons.BASE
SOURCE = LAB / "runs/rts-vox-followup-horizon-v1/nodes/node_0" / horizons.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "replay": Path(horizons.__file__).resolve(),
          "outcomes": horizons.SOURCE, "solver": Path(model.forecast.shortlist.__file__).resolve(),
          "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-followup-horizon-fit-index.json"
TRAIN_HORIZONS = (80, 160)
TYPES = (0, 1, 2, 4)
MARGIN = 0.05
HARM_COST = 1.5
MODES = ("fixed-three", "ridge-continue", "wide-80", "learned-160", "nominated-80", "nominated-160",
         "augmented-80", "augmented-160")


def load_rows():
    measured = json.loads(SOURCE.read_bytes())["cases"]
    previous = {model.paired.case_key(c): c for c in json.loads(horizons.SOURCE.read_bytes())["cases"]}
    assert len(measured) == len(previous) == 40
    for case in measured:
        old = previous.pop(model.paired.case_key(case))
        tables = (SOURCE.parent / case["table"], horizons.SOURCE.parent / old["table"])
        if [model.paired.digest(p) for p in tables] != [case["sha256"], old["sha256"]]:
            raise ValueError(f"Native table hash differs for {tables}")
        references = horizons.load_table(tables[1])
        selected = {row["side"]: horizons.choose_set(row, references[row["side"]])[1] for row in old["states"]}
        traces = horizons.read_traces(tables[0], references, selected)
        for state in case["states"]:
            side = state["side"]
            values = {a: int(references[side][a]["win"]) for a in traces[side]}
            yield dict(case=case, state=state, traces=traces[side], points=values)
    assert not previous


def observation(root, branch):
    _, win, own_alive, other_alive, own_armed, other_armed, own_damage, other_damage, score = root
    _, next_win, next_alive, next_other_alive, next_armed, next_other_armed, next_damage, next_other_damage, next_score = branch
    exchange = (next_other_damage - other_damage) - (next_damage - own_damage)
    local_damage = max(-1, min(1, exchange * 400))
    return [win, (own_alive - other_alive) / 4, (own_armed - other_armed) / 4, other_damage - own_damage,
            (next_win - win) / 2, (next_alive - own_alive) / 4, (other_alive - next_other_alive) / 4,
            (next_armed - own_armed) / 4, (other_armed - next_other_armed) / 4, exchange,
            local_damage, max(-1, min(1, (next_score - score) / 250))]


def features(row, action, horizon):
    i = horizons.HORIZONS.index(horizon)
    trace = row["traces"]
    current = observation(trace[BASE][i], trace[action][i])
    prior = observation(trace[BASE][0], trace[action][0]) if i else []
    return [1, int(tuple(row["state"]["first_action"]) == BASE), *(int(action[0] == k) for k in TYPES), *current, *prior]


def known_delta(row, action, horizon):
    i = horizons.HORIZONS.index(horizon)
    root, branch = (row["traces"][a][i] for a in (BASE, action))
    if min(*root[4:6]) == 0 and min(*branch[4:6]) == 0:
        return (branch[1] - root[1]) / 2
    return None


def train(rows):
    seeds = np.asarray([row["case"]["seed"] for row in rows])
    families = np.asarray([row["case"]["family"] for row in rows])
    folds = {"full": np.ones(len(rows), dtype=bool),
             **{f"seed/{i}": seeds % 4 != i for i in sorted(set(seeds % 4))},
             **{f"family/{name}": families != name for name in sorted(set(families))}}
    data = []
    for i, row in enumerate(rows):
        baseline = row["points"][BASE]
        nominees = {tuple(a) for a in row["state"]["nominees"]} - {BASE}
        extras = set(row["points"]) - nominees - {BASE}
        for actions, weight in ((nominees, 1.0), (extras, 0.25)):
            for action in sorted(actions):
                delta = (row["points"][action] - baseline) / 2
                data.append((i, action, delta, weight / len(actions), actions is nominees))
    indices, actions, targets, mass, nominated = zip(*data, strict=True)
    mask = np.asarray(list(folds.values()))[:, indices] * mass
    positive = np.maximum(0, targets)
    negative = np.maximum(0, -np.asarray(targets))
    batches, examples = [], {}
    for horizon in TRAIN_HORIZONS:
        weights = mask.copy()
        uncertain = np.asarray([known_delta(rows[i], action, horizon) is None for i, action in zip(indices, actions, strict=True)])
        weights *= uncertain
        x = np.asarray([features(rows[i], action, horizon) for i, action in zip(indices, actions, strict=True)])
        penalty = np.diag([2] * 2 + [4] * (x.shape[1] - 2))
        batches.extend((x, w, y, penalty) for w in (weights * nominated, weights) for y in (positive, negative))
        observed = np.asarray(nominated) & uncertain
        examples[horizon] = dict(nominated_uncertain=int(observed.sum()),
                                 nominated_positive=int(np.count_nonzero(positive[observed])),
                                 nominated_negative=int(np.count_nonzero(negative[observed])),
                                 augmented_uncertain=int(uncertain.sum()))
    solved, timing = model.forecast.shortlist.fit(batches, True)
    banks = {horizon: {name: dict(zip(folds, zip(solved[j], solved[j + 1], strict=True), strict=True))
                      for name, j in zip(("nominated", "augmented"), (4 * i, 4 * i + 2), strict=True)}
             for i, horizon in enumerate(TRAIN_HORIZONS)}
    return banks, dict(timing, examples=examples)


def select(row, horizon, bank):
    fixed, prior, learned = (tuple(a) for a in row["state"]["nominees"])
    candidates = ({fixed, prior, learned} if horizon == 80 else {learned}) - {BASE}
    if not candidates:
        return BASE
    root = row["traces"][BASE][horizons.HORIZONS.index(horizon)]
    if root[1] == 1 and root[5] == 0:
        return BASE
    gains = {}
    for action in sorted(candidates):
        exact = known_delta(row, action, horizon)
        if exact is None:
            data = features(row, action, horizon)
            benefit, harm = [model.value(data, weights) / model.forecast.phase.WEIGHT_SCALE for weights in bank]
            exact = max(0, benefit) - HARM_COST * max(0, harm)
        if exact >= MARGIN:
            gains[action] = exact
    return min(gains, key=lambda a: (-gains[a], a), default=BASE)


def assess(rows, banks, split):
    cases = {}
    for row in rows:
        case, state = row["case"], row["state"]
        fold = f"seed/{case['seed'] % 4}" if split == "seed" else f"family/{case['family']}"
        picked = [select(row, h, banks[h][name][fold]) for name in ("nominated", "augmented") for h in TRAIN_HORIZONS]
        indices = [horizons.MODES.index(name) for name in MODES[:4]]
        costs = [state["work"][i] for i in (*indices, indices[2], indices[3], indices[2], indices[3])]
        reference = [state["outcomes"][i] for i in indices]
        outcomes = [*reference, *(row["points"][a] for a in picked)]
        identity = case["seed"], case["opponent"]
        results = cases.setdefault(identity, dict(case, states=[]))
        results["states"].append(dict(side=state["side"], outcomes=outcomes, work=costs, actions=picked))
    cases = list(cases.values())
    comparisons = {name: audit.compare(cases, name, "ridge-continue", MODES) for name in MODES}
    audit.adjust_holm({name: comparisons[name] for name in MODES[4:]})
    strata = {family: {name: audit.compare([c for c in cases if c["family"] == family], name,
                                           "ridge-continue", MODES)["points"][name] for name in MODES}
              for family in sorted({c["family"] for c in cases})}
    return dict(comparisons=comparisons, family=strata, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late-horizon fit assets differ from the request")
    rows = list(load_rows())
    assert len(rows) == 80
    banks, timing = train(rows)
    reports = {split: assess(rows, banks, split) for split in ("seed", "family")}
    output = dict(assets=frozen, margin=MARGIN, harm_cost=HARM_COST, timing=timing, reports=reports,
                  weights={h: {name: result["full"] for name, result in fits.items()} for h, fits in banks.items()})
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    points = {name: value["points"][name] for name, value in reports["seed"]["comparisons"].items()}
    print(json.dumps({"objective": points["nominated-160"], "points": points, "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
