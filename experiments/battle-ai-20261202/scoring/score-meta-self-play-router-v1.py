"""Fit an opening-state choice among the three measured meta controllers."""

import csv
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
transfer = import_module("score-meta-self-play-transfer-v1")
actor = import_module("score-contact-followup-actor-fit-v1")
audit = transfer.audit
SOURCE = transfer.contact.LAB / "runs/rts-vox-meta-self-play-transfer-v1/nodes/node_0" / transfer.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": transfer.ASSETS["scorer"],
          "solver": actor.ASSETS["solver"], "audit": transfer.ASSETS["audit"]}
OUTPUT = "meta-self-play-router-index.json"
POLICIES = ("v18-v18", "selfplay-v18", "committed-v18")
MODES = (*POLICIES, "distance-gate", "learned-net", "learned-risk", "oracle")
DISTANCE = 10
FAR = 64
THRESHOLD = 0.03
HARM_COST = 1.5


def load_first(path, expected):
    states = {}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            if int(row["tick"]) != 0:
                continue
            k = row["arena"], row["side"]
            values = json.loads(row["features"])
            assert k not in states and len(values) == transfer.INPUTS
            assert int(row["reward"]) == expected[k] and all(type(v) is int and 0 <= v <= 127 for v in values)
            states[k] = values
    assert states.keys() == expected.keys()
    return states


def read(data):
    archives = {(c["seed"], c["mixed"], c["arm"]): c for c in data["jobs"]}
    grouped = {}
    for case in data["cases"]:
        grouped.setdefault((case["generation_seed"], case["mixed"]), []).append(case)
    modes = data["modes"]
    selected = [modes.index(name) for name in POLICIES]
    for (seed, mixed), cases in grouped.items():
        features = []
        for arm, index in zip(POLICIES, selected, strict=True):
            expected = {(c["arena"], s["side"]): s["outcomes"][index] for c in cases for s in c["states"]}
            paths = archives[seed, mixed, arm]["tables"]
            name, = (file for file in paths if file.endswith(".tsv"))
            path = SOURCE.parent / name
            assert transfer.digest(path) == paths[name]
            features.append(load_first(path, expected))
        for case in cases:
            for state in case["states"]:
                key = case["arena"], state["side"]
                vec = features[0][key]
                assert all(row[key] == vec for row in features[1:])
                yield dict(**{k: case[k] for k in ("seed", "generation_seed", "mixed", "arena", "family", "deployment")},
                           side=state["side"], outcomes=[state["outcomes"][i] for i in selected],
                           distance=vec[DISTANCE], x=np.asarray([1, *(v / 127 for v in vec[:-1])]))


def train(rows):
    folds = {"full": [True] * len(rows)}
    for seed in sorted({r["generation_seed"] for r in rows}):
        folds[f"seed/{seed}"] = [r["generation_seed"] != seed for r in rows]
    for family in transfer.FAMILIES:
        folds[f"family/{family}"] = [r["family"] != family for r in rows]
    x = np.asarray([r["x"] for r in rows])
    y = np.asarray([r["outcomes"] for r in rows])
    delta = (y[:, 1:] - y[:, :1]) / 2
    w = np.asarray(list(folds.values()))
    penalty = np.eye(x.shape[1]) * 8
    penalty[0, 0] = 4
    targets = [target for col in delta.T for target in (col, np.maximum(col, 0), np.maximum(-col, 0))]
    bank, device = actor.fit.model.forecast.shortlist.fit([(x, w, value, penalty) for value in targets], True)
    return {key: tuple(head[i] for head in bank) for i, key in enumerate(folds)}, dict(
        timing=device, examples=len(rows), improvements=(delta > 0).sum(axis=0).tolist(),
        regressions=(delta < 0).sum(axis=0).tolist())


def evaluate(row, bank):
    scores = (np.asarray(bank) @ row["x"] / actor.fit.model.forecast.phase.WEIGHT_SCALE).reshape(2, 3)
    signed = scores[:, 0]
    safe = np.maximum(scores[:, 1], 0) - HARM_COST * np.maximum(scores[:, 2], 0)
    chosen = [0, 1, 2, 2 if row["distance"] >= FAR else 0]
    for values in (signed, safe):
        best = int(np.argmax(values))
        chosen.append(best + 1 if values[best] >= THRESHOLD else 0)
    y = row["outcomes"]
    chosen.append(int(np.argmax(y)))
    return dict(side=row["side"], outcomes=[y[i] for i in chosen], chosen=chosen)


def summary(rows, banks, key):
    grouped = {}
    for row in rows:
        identity = row["seed"], row["mixed"], row["arena"]
        c = grouped.setdefault(identity, {**{k: row[k] for k in ("seed", "generation_seed", "family", "mixed", "deployment", "arena")},
                                          "states": []})
        c["states"].append(evaluate(row, banks[key(row)]))
    cases = list(grouped.values())
    states = [s for c in cases for s in c["states"]]
    assert all({s["side"] for s in c["states"]} == set(transfer.SIDES) for c in cases)
    comparisons = {}
    for arm in MODES[4:6]:
        for base in (MODES[0], MODES[3]):
            a, b = MODES.index(arm), MODES.index(base)
            comparisons[f"{arm}/{base}"] = dict(**audit.paired(cases, arm, base, MODES),
                improved_games=sum(s["outcomes"][a] > s["outcomes"][b] for s in states),
                regressed_games=sum(s["outcomes"][a] < s["outcomes"][b] for s in states))
    audit.adjust_holm(comparisons)
    return dict(points={k: mean((s["outcomes"][i] + 1) / 2 for s in states) for i, k in enumerate(MODES)},
                selected={k: {mode: sum(s["chosen"][i] == j for s in states) for j, mode in enumerate(POLICIES)}
                          for i, k in enumerate(MODES)},
                deployment={scope: {k: mean((s["outcomes"][i] + 1) / 2 for c in block for s in c["states"])
                                    for i, k in enumerate(MODES)}
                            for scope, block in audit.grouped(cases, ("deployment",)).items()},
                comparisons=comparisons, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen self-play routing inputs differ from the request")
    data = json.loads(SOURCE.read_bytes())
    rows = list(read(data))
    assert len(rows) == data["summary"]["games_per_arm"] == 120
    banks, timing = train(rows)
    reports = {"seed": summary(rows, banks, lambda r: f"seed/{r['generation_seed']}"),
               "family": summary(rows, banks, lambda r: f"family/{r['family']}")}
    result = dict(assets=frozen, modes=MODES, policies=POLICIES, timing=timing, reports=reports,
                  weights=banks["full"], threshold=THRESHOLD, harm_cost=HARM_COST)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["points"]["learned-risk"],
                      "points": {k: v["points"] for k, v in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
