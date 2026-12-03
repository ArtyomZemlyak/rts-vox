"""Fit cost-sensitive second-order rankers on the current controller's trajectories."""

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
current = import_module("score-contact-current-followup-v1")
historical = import_module("score-contact-followup-training-v1")
model, audit = current.model, current.audit
SOURCE = current.LAB / "runs/rts-vox-current-followup-v1/nodes/node_0" / current.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "replay": Path(current.__file__).resolve(),
          "historical_loader": Path(historical.__file__).resolve(), "recorded": historical.ASSETS["recorded"],
          "recorded_reader": Path(historical.recorded.__file__).resolve(),
          "followup": Path(current.followup.__file__).resolve(), "outcome": Path(model.__file__).resolve(),
          "solver": Path(model.forecast.shortlist.__file__).resolve(),
          "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-current-followup-fit-index.json"
BASE = current.BASE
MODES = ("fixed-three", "ridge-continue", "old-direct", "old-conservative", "matched-net", "matched-risk", "combined-risk")
FITTED = MODES[-3:]
MARGIN = 0.05
HARM_COST = 1.5


def load_current():
    source = json.loads(SOURCE.read_bytes())
    if source["delay"] != current.followup.DELAY or source["followup_horizon"] != current.followup.LATE_HORIZON:
        raise ValueError("Current second-order labels use a different timeline")
    current_cases = source["cases"]
    arenas = set()
    for case in current_cases:
        family, seed, deployment, opponent = model.paired.case_key(case)
        prefix = "approach" if deployment == "approach" else "generated"
        table = SOURCE.parent / case["table"]
        if model.paired.digest(table) != case["sha256"]:
            raise ValueError(f"Second-order table hash differs for {table}")
        sides, identities = current.followup.read_labels(table, f"{prefix}_{family}_{seed}_00", recorded_policy=True)
        for state in case["states"]:
            side = state["side"]
            deadline, first, work, tick = identities[side]
            if (deadline, first, tick, sides[side][BASE]["outcome"]) != (
                state["first_tick"], tuple(state["first_action"]), state["second_tick"], state["outcomes"][1]
            ) or any(work):
                raise ValueError(f"Second-order identity differs for {table}/{side}")
            options = {a: model.Order(row["features"], float(row["preview_score"]), row["outcome"])
                       for a, row in sides[side].items()}
            battle = model.Battle("current", family, seed, deployment, opponent, side, options)
            identity = seed, opponent, side
            assert identity not in arenas
            arenas.add(identity)
            yield case, state, battle
    assert len(arenas) == 80


def static_features(battle, action):
    return model.features(battle.orders, action)[0]


def training_matrix(battles):
    row_indices, inputs, outcomes, masses = [], [], [], []
    for i, battle in enumerate(battles):
        baseline = battle.orders[BASE].outcome
        candidates = sorted(set(battle.orders) - {BASE})
        for action in candidates:
            row_indices.append(i)
            inputs.append(static_features(battle, action))
            outcomes.append((battle.orders[action].outcome - baseline) / 2)
            masses.append(1 / len(candidates))
    features = np.asarray(inputs) / model.SCALE
    return np.asarray(row_indices), features, np.asarray(outcomes), np.asarray(masses)


def train(matched, previous):
    battles = [*matched, *previous]
    starts = {battle.seed for battle in matched}
    if starts.intersection(battle.seed for battle in previous):
        raise ValueError("Current and historical training maps overlap")
    seed_group = np.asarray([battle.seed % 4 for battle in battles])
    family_group = np.asarray([battle.family for battle in battles])
    folds = {"full": np.ones(len(battles), dtype=bool),
             **{f"seed/{i}": seed_group != i for i in sorted({seed % 4 for seed in starts})},
             **{f"family/{name}": family_group != name for name in sorted(set(family_group))}}
    row_indices, inputs, outcomes, masses = training_matrix(battles)
    weights = np.asarray(list(folds.values()))[:, row_indices] * masses
    matched_rows = row_indices < len(matched)
    # Historical trajectories receive half the sample mass of a current trajectory.
    combined_weight = weights * np.where(matched_rows, 1, 0.5)
    matched_weight = weights * matched_rows
    block = [2] * (1 + len(model.KINDS)) + [8] * model.WIDTH + [16] * model.WIDTH
    ridge = np.diag(block)
    gain, harm = np.maximum(0, outcomes), np.maximum(0, -outcomes)
    batches = [(inputs, matched_weight, outcomes, ridge)]
    batches.extend((inputs, weights, target, ridge)
                   for weights in (matched_weight, combined_weight) for target in (gain, harm))
    weights, timing = model.forecast.shortlist.fit(batches, True)
    net, matched_gain, matched_harm, combined_gain, combined_harm = weights
    banks = ([(row,) for row in net], zip(matched_gain, matched_harm, strict=True),
             zip(combined_gain, combined_harm, strict=True))
    parameters = {name: dict(zip(folds, bank, strict=True)) for name, bank in zip(FITTED, banks, strict=True)}
    return parameters, dict(timing, alternatives=len(outcomes), current_alternatives=int(matched_rows.sum()),
                            current_positive=int((matched_rows & (outcomes > 0)).sum()),
                            current_negative=int((matched_rows & (outcomes < 0)).sum()))


def choose(battle, bank):
    scores = {}
    denominator = model.SCALE * model.forecast.phase.WEIGHT_SCALE
    for action in sorted(set(battle.orders) - {BASE}):
        inputs = static_features(battle, action)
        prediction = [model.value(inputs, coefficients) / denominator for coefficients in bank]
        score = prediction[0] if len(prediction) == 1 else max(0, prediction[0]) - HARM_COST * max(0, prediction[1])
        if score >= MARGIN:
            scores[action] = score
    return min(scores, key=lambda a: (-scores[a], a), default=BASE)


def assess(rows, parameters, split):
    cases = {}
    for case, state, battle in rows:
        fold = f"seed/{battle.seed % 4}" if split == "seed" else f"family/{battle.family}"
        next_orders = [choose(battle, parameters[name][fold]) for name in FITTED]
        observed = [state["outcomes"][current.MODES.index(name)] for name in
                    ("fixed-three", "ridge-continue", "direct-second", "direct-second-margin")]
        outcomes = [*observed, *(battle.orders[a].outcome for a in next_orders)]
        work = [state["work"][0], *[state["work"][1]] * (len(MODES) - 1)]
        key = case["seed"], case["opponent"]
        paired = cases.setdefault(key, dict(case, states=[]))
        paired["states"].append(dict(side=state["side"], outcomes=outcomes, work=work,
                                     second_orders=next_orders, second_tick=state["second_tick"]))
    cases = list(cases.values())
    comparisons = {name: audit.compare(cases, name, "ridge-continue", MODES) for name in MODES}
    audit.adjust_holm({name: comparisons[name] for name in FITTED})
    strata = {}
    for field in ("family", "deployment", "opponent", "mixed"):
        strata[field] = {}
        for key in sorted({c[field] for c in cases}):
            group = [c for c in cases if c[field] == key]
            strata[field][str(key)] = {name: audit.compare(group, name, "ridge-continue", MODES)["points"][name]
                                       for name in MODES}
    return dict(comparisons=comparisons, strata=strata, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen fit assets do not match")
    rows = list(load_current())
    previous = historical.load_recorded(ASSETS["recorded"])
    parameters, timing = train([battle for _, _, battle in rows], previous)
    reports = {split: assess(rows, parameters, split) for split in ("seed", "family")}
    output = dict(assets=frozen, margin=MARGIN, harm_cost=HARM_COST, historical_states=len(previous),
                  timing=timing, weights={name: choices["full"] for name, choices in parameters.items()},
                  reports=reports)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    points = {name: measures["points"][name] for name, measures in reports["seed"]["comparisons"].items()}
    print(json.dumps({"objective": points["matched-risk"], "points": points, "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
