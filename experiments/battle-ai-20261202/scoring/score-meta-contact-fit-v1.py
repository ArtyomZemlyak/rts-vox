"""Fit game outcome deltas on matched RTS contact trials."""

from collections import Counter
from importlib import import_module
import json
import os
from pathlib import Path
import sys

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
trials = import_module("score-meta-contact-trials-v1")
formation = trials.formation
solver = formation.absolute.actor.fit.model.forecast.shortlist
audit = formation.absolute.audit
LABELS = trials.LAB / "runs/rts-vox-meta-contact-trials-v2/nodes/node_0" / trials.OUTPUT
OUTPUT = "meta-contact-fit-index.json"
ASSETS = {"scorer": Path(__file__).resolve(), "trials": Path(trials.__file__).resolve(),
          "fixed_gate": trials.ASSETS["fixed_gate"], "solver": Path(solver.__file__).resolve(),
          "audit": Path(audit.__file__).resolve(), "labels": LABELS}
MODELS = ("clock", "order", "preview-80", "preview-160")
CONTROLS = ("continue", "fixed-80", "fixed-160")
MODES = (*CONTROLS, *MODELS)
FEATURE_SCALE = 12_000
SWITCH_MARGIN = 0.02
EXCHANGE_SCALE = np.asarray((4, 4, 80, 80, 5, 5, 5, 5, 1024, 1024, 5, 5))


def vectors(row, base, arm):
    tick = base["tick"]
    clock = np.asarray((1, arm["arm"][0] == 0, tick / 400, base["fire"] / 400, row["opening_context"][10] / 127))
    order = np.concatenate((clock, np.asarray(arm["features"]) / FEATURE_SCALE,
                            np.clip(np.asarray(base["exchange"]) / EXCHANGE_SCALE, 0, 3)))
    phases = []
    for before, after in zip(base["preview"], arm["preview"], strict=True):
        scale = np.asarray((160, 1, 4, 4, 700))
        delta = (np.asarray(after[:5]) - before[:5]) / scale
        environment = (np.asarray(after[5]) - before[5]) / EXCHANGE_SCALE
        phases.append(np.concatenate((np.asarray(before[:5]) / scale, delta, np.clip(environment, -3, 3))))
    return clock, order, np.concatenate((order, phases[0])), np.concatenate((order, *phases))


def compile_rows(rows):
    for row in rows:
        row["behavior"] = "salvo" if row["reused"] else row["opponent"]
        base = trials.baseline(row)
        row["base"] = base
        row["fixed"] = [trials.fixed(row, phase) for phase in range(2)]
        row["candidates"] = [(arm, vectors(row, base, arm)) for arm in row["arms"] if arm is not base]


def fit(rows):
    splits = [("all", np.ones(len(rows), dtype=bool))]
    for field in ("seed", "family", "behavior"):
        for value in sorted({row[field] for row in rows}):
            splits.append((f"{field}/{value}", np.asarray([row[field] != value for row in rows])))
    examples = [(i, vector, (arm["win"] - row["base"]["win"]) / 2, 1 / len(row["candidates"]))
                for i, row in enumerate(rows) for arm, vector in row["candidates"]]
    owners, inputs, y, mass = zip(*examples, strict=True)
    weights = np.asarray([mask for _, mask in splits])[:, owners] * mass
    work = []
    for coordinates in zip(*inputs, strict=True):
        x = np.asarray(coordinates)
        penalty = np.eye(x.shape[1]) * 6
        penalty[0, 0] = 2
        work.append((x, weights, np.asarray(y), penalty))
    parameters, timing = solver.fit(work, True)
    return {key: p for (key, _), p in zip(splits, zip(*parameters, strict=True), strict=True)}, timing, len(examples)


def select(row, model, parameters):
    base = row["base"]
    phase = model - 2

    def resolved(arm):
        if phase < 0:
            return None
        frame = arm["preview"][phase]
        return frame[1] if min(frame[2:4]) == 0 else None

    if not row["candidates"] or resolved(base) == 1:
        return base
    best_arm, highest = base, SWITCH_MARGIN
    for arm, vector in row["candidates"]:
        actual = resolved(arm)
        if actual == -1:
            continue
        predicted = float(vector[model] @ parameters / formation.absolute.VALUE_SCALE)
        if actual is not None and resolved(base) is not None:
            predicted = (actual - resolved(base)) / 2
        if predicted > highest:
            best_arm, highest = arm, predicted
    return best_arm


def evaluate(rows, bank, choose_split):
    records, work, interventions = [], Counter(), Counter()
    for row in rows:
        base = row["base"]
        weights = bank[choose_split(row)]
        picks = (base, *row["fixed"], *(select(row, i, w) for i, w in enumerate(weights)))
        for mode, pick in zip(MODES, picks, strict=True):
            interventions[mode] += pick is not base
        for phase in range(2):
            ticks = sum(arm["preview"][phase][0] for arm in row["arms"]) if row["candidates"] else 0
            work[CONTROLS[phase + 1]] += ticks
            work[MODELS[phase + 2]] += ticks
        keys = ("seed", "family", "opponent", "deployment", "roster")
        records.append({**{key: row[key] for key in keys}, "states": [dict(outcomes=[pick["win"] for pick in picks])]})
    groups = {field: {key: formation.absolute.points(group, MODES) for key, group in audit.grouped(records, (field,)).items()}
              for field in ("family", "opponent", "deployment", "roster")}
    comparisons = {model: {reference: audit.paired(records, model, reference, MODES) for reference in CONTROLS}
                   for model in MODELS}
    by_seed = {}
    for record in records:
        by_seed.setdefault(record["seed"], []).append(record)
    seed_points = [formation.absolute.points(group, MODES) for group in by_seed.values()]
    for model, references in comparisons.items():
        for reference, comparison in references.items():
            deltas = [points[model] - points[reference] for points in seed_points]
            samples = np.random.default_rng(20261203).choice(deltas, size=(10000, len(deltas)), replace=True)
            comparison["seed_bootstrap_95"] = np.quantile(samples.mean(axis=1), (0.025, 0.975)).tolist()
    return dict(games=len(records), points=formation.absolute.points(records, MODES), groups=groups,
                comparison=comparisons, forecast_ticks=dict(work), switches=dict(interventions))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: trials.transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen contact fitting inputs differ from the request")
    labels = json.loads(LABELS.read_bytes())
    assert labels["assets"] == {key: trials.transfer.digest(path) for key, path in trials.ASSETS.items()}
    for artifact in labels["tables"]:
        assert trials.transfer.digest(LABELS.parent / artifact["table"]) == artifact["sha256"]
    rows = labels["rows"]
    compile_rows(rows)
    training = [r for r in rows if r["seed"] in trials.direction.TRAIN]
    held = [r for r in rows if r["seed"] in trials.direction.HOLDOUT]
    assert len(training) == len(held) == 180
    bank, timing, examples = fit(training)
    validation = evaluate(held, bank, lambda _: "all")
    result = dict(assets=frozen, timing=timing, training_examples=examples, weights=bank["all"],
                  training=evaluate(training, bank, lambda row: f"seed/{row['seed']}"),
                  held=validation, unseen_family=evaluate(held, bank, lambda row: f"family/{row['family']}"),
                  unseen_behavior=evaluate(held, bank, lambda row: f"behavior/{row['behavior']}"))
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=validation["points"]["preview-160"] - validation["points"]["fixed-160"],
                          held=validation["points"], timing=timing, examples=examples)), flush=True)


if __name__ == "__main__":
    main()
