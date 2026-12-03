"""Learn whether to issue the second order now or wait from state features."""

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
timing = import_module("score-contact-followup-timing-v1")
actor = import_module("score-contact-followup-actor-fit-v1")
plan, phases, BASE, long, audit = timing.plan, timing.phases, timing.BASE, timing.long, timing.audit
SOURCE = long.LAB / "runs/rts-vox-followup-timing-v1/nodes/node_0" / timing.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": timing.ASSETS["scorer"],
          "scout_archive": plan.second.SOURCE, "solver": actor.ASSETS["solver"], "audit": actor.ASSETS["audit"]}
OUTPUT = "contact-followup-timing-fit-index.json"
MODES = ("delay-40", "delay-120", "learned-timing", "learned-timing-cost", "timing-oracle")
HARM_COST = 1.5
COST_VALUE = 0.025
ACTION_MARGIN = 0.015


def features(rows, first_action):
    baseline = rows[BASE]
    tick = int(baseline["tick"])
    elapsed = tick - int(baseline["first_tick"])
    if tick < 0 or elapsed >= timing.LATE:
        return None
    own = [a for a in sorted(rows) if a[0] == 1][:3]
    if not own:
        return None
    context = np.asarray([json.loads(rows[a]["context"]) for a in own], dtype=np.float64) / actor.fit.model.SCALE
    assert all(np.array_equal(c[:8], context[0, :8]) for c in context)
    geometry = context[:, 15:23]
    return np.concatenate(([1, elapsed / timing.LATE, len(own) / 3, *[int(first_action[0] == k) for k in range(5)]],
                           context[0, :8], geometry.mean(axis=0), np.ptp(geometry, axis=0)))


def read():
    controls = {long.paired.case_key(c): c for c in json.loads(plan.second.SOURCE.read_bytes())["cases"]}
    cases = json.loads(SOURCE.read_bytes())["cases"]
    for case in cases:
        old = controls[long.paired.case_key(case)]
        name, = (n for n in old["tables"] if n.endswith("-scout.tsv"))
        raw = long.read_verified(plan.second.SOURCE.parent / name, old["tables"][name])
        for state in case["states"]:
            previous = raw[state["side"]]
            assert tuple(json.loads(previous[BASE]["first_action"])) == tuple(state["first_action"])
            assert int(previous[BASE]["tick"]) == state["second_tick"][0]
            yield dict(**{k: case[k] for k in phases.KEYS}, state=state,
                       features=features(previous, state["first_action"]))


def train(rows):
    folds = {"full": [True] * len(rows)}
    for group in range(4):
        folds[f"seed/{group}"] = [r["seed"] % 4 != group for r in rows]
    for family in sorted({r["family"] for r in rows}):
        folds[f"family/{family}"] = [r["family"] != family for r in rows]
    valid = [i for i, row in enumerate(rows) if row["features"] is not None]
    inputs = np.asarray([rows[i]["features"] for i in valid])
    delta = np.asarray([(rows[i]["state"]["outcomes"][1] - rows[i]["state"]["outcomes"][2]) / 2 for i in valid])
    cost = np.asarray([(sum(rows[i]["state"]["work"][1][:3]) - sum(rows[i]["state"]["work"][2][:3])) / 160
                       for i in valid])
    w = np.asarray(list(folds.values()))[:, valid]
    penalty = np.eye(inputs.shape[1]) * 12
    penalty[0, 0] = 4
    targets = (np.maximum(delta, 0), np.maximum(-delta, 0), cost)
    bank, device = actor.fit.model.forecast.shortlist.fit([(inputs, w, label, penalty) for label in targets], True)
    return {key: tuple(head[i] for head in bank) for i, key in enumerate(folds)}, dict(
        timing=device, examples=len(delta), early_improves=int((delta > 0).sum()), early_harms=int((delta < 0).sum()))


def evaluate(row, bank):
    x, previous = row["features"], row["state"]
    chosen = [1, 2]
    if x is None:
        chosen.extend([2, 2])
    else:
        gain, harm, cost = np.asarray(bank) @ x / actor.fit.model.forecast.phase.WEIGHT_SCALE
        value = max(0, gain) - HARM_COST * max(0, harm)
        chosen.extend(1 if value - penalty * cost > ACTION_MARGIN else 2 for penalty in (0, COST_VALUE))
    chosen.append(3)
    return dict(side=previous["side"], outcomes=[previous["outcomes"][i] for i in chosen],
                actions=[previous["actions"][i] for i in chosen], work=[previous["work"][i] for i in chosen],
                early=[i == 1 for i in chosen])


def assess(rows, banks, fold):
    grouped = {}
    for row in rows:
        key = row["seed"], row["opponent"]
        case = grouped.setdefault(key, {**{k: row[k] for k in phases.KEYS}, "states": []})
        case["states"].append(evaluate(row, banks[fold(row)]))
    cases = list(grouped.values())
    audit.normalize(cases, MODES)
    comparison = {f"{arm}/{base}": audit.compare(cases, arm, base, MODES)
                  for arm in MODES[2:4] for base in MODES[:2]}
    audit.adjust_holm(comparison)
    states = [state for case in cases for state in case["states"]]
    return dict(games=len(states), points={k: mean((s["outcomes"][i] + 1) / 2 for s in states) for i, k in enumerate(MODES)},
                forecast_ticks={k: sum(sum(s["work"][i][:3]) for s in states) for i, k in enumerate(MODES)},
                early={k: sum(s["early"][i] for s in states) for i, k in enumerate(MODES[:4])},
                comparisons=comparison, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen timing training inputs differ from the request")
    rows = list(read())
    assert len(rows) == 80 and len({r["seed"] for r in rows}) == 20
    banks, device = train(rows)
    reports = {"seed": assess(rows, banks, lambda r: f"seed/{r['seed'] % 4}"),
               "family": assess(rows, banks, lambda r: f"family/{r['family']}")}
    result = dict(assets=frozen, modes=MODES, reports=reports, timing=device, weights=banks["full"],
                  cost_value=COST_VALUE, harm_cost=HARM_COST, action_margin=ACTION_MARGIN)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["points"]["learned-timing-cost"],
                      "points": {k: v["points"] for k, v in reports.items()}, "timing": device}), flush=True)


if __name__ == "__main__":
    main()
