"""Fit the eventual outcome of swapping a new kind of order into a fixed forecast slot."""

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
expanded = import_module("score-contact-followup-menu-expansion-v1")
extension, model, BASE = expanded.extension, expanded.model, expanded.BASE
fit, audit, long = extension.fit, extension.audit, expanded.long
SOURCE = expanded.LAB / "runs/rts-vox-followup-menu-expansion-v1/nodes/node_0" / expanded.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": expanded.ASSETS["scorer"],
          "selection": expanded.ASSETS["selection"], "prior": expanded.PRIOR,
          "solver": Path(model.forecast.shortlist.__file__).resolve(), "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-followup-menu-fit-index.json"
MODES = ("fixed-160-2", "swap-route", "swap-target", "swap-pair", "learned-net", "learned-risk")
THRESHOLD = 0.035
HARM_COST = 1.5


def vectors(menu, fixed, proposed, prior):
    static = {action: np.asarray(expanded.static_features(row)) / model.SCALE
              for action, row in menu.items() if action[0] in (0, 1, 2)}
    original = fixed[2]
    anchors = fixed[:2]
    present = set(anchors)
    preferred = np.asarray(prior) / model.forecast.phase.WEIGHT_SCALE
    strongest_anchor = max(static[a] @ preferred for a in anchors)
    dropped = static[original]
    anchor_mean = np.mean([static[a] for a in anchors], axis=0)
    first_kind = json.loads(menu[BASE]["first_action"])[0]
    output = {}
    for action in proposed.values():
        parts = expanded.components(action)
        change = np.mean([static[a] for a in parts], axis=0)
        spread = np.abs(static[parts[0]] - static[parts[-1]]) / 2
        overlaps = len(present.intersection(parts))
        flags = [1, *(int(action[0] == k) for k in expanded.KINDS), *(int(first_kind == k) for k in range(5)),
                 overlaps / 2, int(original in parts),
                 float(change @ preferred - dropped @ preferred), float(change @ preferred - strongest_anchor)]
        output[action] = np.array([*flags, *(change - dropped), *(change - anchor_mean), *spread])
    return output


def load(prior):
    data = json.loads(SOURCE.read_bytes())
    fresh_root = SOURCE.parent
    past_root = expanded.SOURCE.parent
    for case in data["cases"]:
        original = long.read_verified(Path(case["original"]), case["original_sha256"])
        baseline = long.read_verified(past_root / case["table"], case["sha256"])
        branches = {}
        for path, digest in case["new_table"].items():
            branches = long.read_verified(fresh_root / path, digest)
        for state in case["states"]:
            side = state["side"]
            fixed = tuple(map(tuple, state["fixed"]))
            nominees = {name: tuple(row["added"]) for name, row in state["options"].items()}
            assert nominees == expanded.propose(original[side], fixed, prior)
            observations = {**baseline[side], **branches.get(side, {})}
            control, options = expanded.choices(observations, fixed, nominees)
            assert control[0] == tuple(state["baseline"]["action"]) and control[1] == state["baseline"]["work"]
            features = vectors(original[side], fixed, nominees, prior) if nominees else {}
            for name, (action, work, _) in options.items():
                saved = state["options"][name]
                assert action == tuple(saved["action"]) and work == saved["work"]
                assert saved["outcome"] == int(original[side][action]["win"])
            assert state["baseline"]["outcome"] == int(original[side][control[0]]["win"])
            yield dict(**{k: case[k] for k in (*expanded.phases.KEYS, "cohort")}, **state,
                       features={name: features[action] for name, action in nominees.items()})


def train(rows):
    folds = {"full": [True] * len(rows), "cohort/recorded": [r["cohort"] == "recorded" for r in rows]}
    folds.update({f"seed/{i}": [r["cohort"] == "recorded" or r["seed"] % 4 != i for r in rows] for i in range(4)})
    for family in sorted({r["family"] for r in rows}):
        folds[f"family/{family}"] = [r["family"] != family for r in rows]
    samples = [(i, r["features"][name], (trial["outcome"] - r["baseline"]["outcome"]) / 2,
                (1.0 if r["cohort"] == "current" else 0.6) / len(r["options"]))
               for i, r in enumerate(rows) for name, trial in r["options"].items()]
    owners, inputs, targets, mass = zip(*samples, strict=True)
    x, y = np.asarray(inputs), np.asarray(targets)
    w = np.asarray(list(folds.values()))[:, owners] * mass
    penalty = np.eye(x.shape[1]) * 12
    penalty[0, 0] = 4
    targets = (y, np.maximum(0, y), np.maximum(0, -y))
    weights, timing = model.forecast.shortlist.fit([(x, w, target, penalty) for target in targets], True)
    return {name: tuple(head[i] for head in weights) for i, name in enumerate(folds)}, dict(
        timing, examples=len(y), improved=int((y > 0).sum()), harmed=int((y < 0).sum()))


def select(features, bank, risk):
    score = {}
    for name, x in features.items():
        net, gain, harm = np.asarray(bank) @ x / model.forecast.phase.WEIGHT_SCALE
        worth = max(0, gain) - HARM_COST * max(0, harm) if risk else net
        if worth >= THRESHOLD:
            score[name] = worth
    return min(score, key=lambda name: (-score[name], name), default=None)


def evaluate(row, bank):
    choices = (None, *expanded.GROUPS, select(row["features"], bank, False), select(row["features"], bank, True))
    trials = [row["options"].get(name, row["baseline"]) for name in choices]
    return dict(side=row["side"], outcomes=[r["outcome"] for r in trials], work=[r["work"] for r in trials],
                actions=[r["action"] for r in trials], choices=choices)


def summarize(cases):
    audit.normalize(cases, MODES)
    rows = [r for case in cases for r in case["states"]]
    comparisons = {name: audit.compare(cases, name, MODES[0], MODES) for name in MODES[1:]}
    audit.adjust_holm(comparisons)
    return dict(points={name: mean((r["outcomes"][i] + 1) / 2 for r in rows) for i, name in enumerate(MODES)},
                ticks={name: sum(sum(r["work"][i][:3]) for r in rows) for i, name in enumerate(MODES)},
                changes={name: sum(r["choices"][i] is not None for r in rows) for i, name in enumerate(MODES) if i >= 4},
                comparisons=comparisons)


def report(rows, banks, split):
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
        raise ValueError("Frozen expanded-menu fit inputs differ from the request")
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    rows = list(load(prior))
    weights, timing = train(rows)
    reports = {split: report(rows, weights, split) for split in ("seed", "family", "cohort")}
    result = dict(assets=frozen, modes=MODES, reports=reports, weights=weights["full"], timing=timing,
                  threshold=THRESHOLD, harm_cost=HARM_COST)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["learned-risk"],
                      "seed": reports["seed"]["summary"]["points"], "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
