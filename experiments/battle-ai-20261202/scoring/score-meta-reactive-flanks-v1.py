"""Measure when a single RTS flanker should return to a cooperative volley."""

import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
paired = import_module("score-meta-paired-flanks-v1")
fit, combined, sparse, transfer, absolute = paired.fit, paired.combined, paired.sparse, paired.transfer, paired.absolute
LAB = paired.LAB
WORKER = LAB / "scoring/train_battle_meta_reactive_flanks_v1.exe"
SOURCE = LAB / "runs/rts-vox-meta-reactive-flanks-v1/nodes/node_0/meta-reactive-flanks-index.json"
MODEL = LAB / "runs/rts-vox-meta-reactive-flanks-fit-v1/nodes/node_0/meta-reactive-flanks-fit-index.json"
OUTPUT = {"labels": SOURCE.name, "fit": MODEL.name, "transfer": "meta-reactive-flanks-transfer-index.json"}
ASSETS = {**paired.fresh.ASSETS, "scorer": Path(__file__).resolve(), "paired_reader": paired.ASSETS["scorer"],
          "fresh_results": paired.SOURCE, "reactive_worker": WORKER}
OPPONENTS = paired.OPPONENTS
TRAIN = paired.TRAIN
HOLDOUT = paired.HOLDOUT
MODES = ("fixed-320", "combine-fixed-route", "clear-lane", "loaded-in-lane", "learned-release")
PARENTS = tuple(a for a, parent in combined.COMBINED.items() if sparse.corpus.ACTIONS[parent] in ("left", "right"))
CLEAR, LOADED = tuple(tuple(range(start, start + len(PARENTS))) for start in
                      (combined.ACTION_COUNT, combined.ACTION_COUNT + len(PARENTS)))
REPLACES = {action: parent for actions in (CLEAR, LOADED) for action, parent in zip(actions, PARENTS, strict=True)}


def variants(state, geo):
    fixed = tuple(state["pairs"][1])
    pairs = [fixed]
    controls = []
    for actions in (CLEAR, LOADED):
        first = 0
        for action in actions:
            parent = REPLACES[action]
            if parent in fixed and geo[action][0]:
                keep, = set(fixed) - {parent}
                first = first or len(pairs)
                pairs.append((keep, action))
        controls.append(first)
    return pairs, controls


def inputs(context, pairs, geometry):
    context = np.asarray(context) / 127
    scale = sparse.fresh.horizon.pairwise.CANDIDATE_SCALES
    actions = np.eye(combined.ACTION_COUNT)
    return {i: np.concatenate(([1, action in LOADED], context, actions[keep], actions[REPLACES[action]],
                              np.clip(geometry[action] / scale, 0, 1), np.clip(geometry[keep] / scale, 0, 1)))
            for i, (keep, action) in enumerate(pairs[1:], 1)}


def check_geometry(geo):
    assert all(geo[a] == geo[parent] for a, parent in REPLACES.items())
    assert all(not geo[a][0] or geo[a][1] == 1 for a in REPLACES)


STUDY = paired.OpeningStudy(WORKER, ("--meta-reactive-flanks",), (*CLEAR, *LOADED), variants, inputs, check_geometry)


def assets(phase):
    if phase == "labels":
        return ASSETS
    if phase == "fit":
        return {**ASSETS, "labels": SOURCE}
    return {**ASSETS, "labels": SOURCE, "frozen_model": MODEL}


def collect(seeds, weights=None):
    controls = paired.create_controls(STUDY.action_count)
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: paired.collect(job, controls, weights, study=STUDY), paired.source_jobs(seeds)))
    assert sum(len(job["states"]) for job in jobs) == 40 * len(seeds)
    model = weights is not None
    summary = paired.summarize(jobs, model=model, modes=MODES, new_actions=STUDY.new_actions)
    if model:
        objective = summary["comparison"]["pooled"]["learned-release"]["delta_points"]
    else:
        objective = mean(summary["ceiling"][opp] - summary["groups"]["opponent"][opp]["combine-fixed-route"]
                         for opp in OPPONENTS)
    return dict(seeds=seeds, modes=MODES if model else MODES[:-1], jobs=jobs, summary=summary), objective


def train():
    labels = json.loads(SOURCE.read_bytes())
    assert set(labels["seeds"]) == set(TRAIN) and set(TRAIN).isdisjoint(HOLDOUT)
    jobs = labels["jobs"]
    rows = []
    for job in jobs:
        for info in job["tables"].values():
            assert transfer.digest(SOURCE.parent / info["table"]) == info["sha256"]
        for state in job["states"]:
            geometry = {int(key): v for key, v in state["geometry"].items()}
            truth = np.asarray([state["outcomes"][opp] for opp in OPPONENTS])
            rows.append(dict(seed=job["seed"], mixed=job["mixed"], family=state["family"],
                             inputs=inputs(state["context"], state["pairs"], geometry), delta=(truth - truth[:, :1]) / 2))
    assert len(rows) == 40 * len(TRAIN)
    splits = {key: sorted({r[key] for r in rows}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(rows), **{f"{key}/{value}": [r[key] != value for r in rows]
             for key, groups in splits.items() for value in groups}}
    weights, timing = fit.fit(rows, folds)
    reports = {}
    for split in splits:
        decisions = iter(fit.cautious({i: x @ weights[f"{split}/{r[split]}"][1] / absolute.VALUE_SCALE
                                       for i, x in r["inputs"].items()}, fit.MARGIN) for r in rows)
        decided = [dict(job, states=[dict(state, learned=next(decisions)) for state in job["states"]]) for job in jobs]
        reports[split] = paired.summarize(decided, model=True, modes=MODES, new_actions=STUDY.new_actions)
    objective = reports["seed"]["comparison"]["pooled"]["learned-release"]["delta_points"]
    return dict(weights=weights["full"][1], margin=fit.MARGIN, reports=reports, timing=timing, modes=MODES), objective


def main():
    phase = sys.argv[2]
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in assets(phase).items()}:
        raise ValueError("Frozen single-flank release inputs differ from the request")
    if phase == "labels":
        result, objective = collect(TRAIN)
    elif phase == "fit":
        result, objective = train()
    else:
        assert phase == "transfer"
        model = json.loads(MODEL.read_bytes())
        assert model["margin"] == fit.MARGIN and model["assets"]["labels"] == frozen["labels"]
        assert set(TRAIN).isdisjoint(HOLDOUT)
        result, objective = collect(HOLDOUT, np.asarray(model["weights"]))
    Path(OUTPUT[phase]).write_text(json.dumps(dict(assets=frozen, **result), indent=2) + "\n", encoding="utf-8")
    summary = result["reports"]["seed"] if phase == "fit" else result["summary"]
    print(json.dumps(dict(objective=objective, points=summary["groups"]["opponent"],
                          actions=summary["paired_action_counts"], timing=result.get("timing"))), flush=True)


if __name__ == "__main__":
    main()
