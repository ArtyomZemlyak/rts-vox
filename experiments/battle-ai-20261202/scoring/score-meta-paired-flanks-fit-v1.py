"""Fit and check a bounded RTS paired-flank selector from matched game outcomes."""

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
flanks = import_module("score-meta-paired-flanks-v1")
fit, transfer = flanks.fit, flanks.transfer
SOURCE = flanks.LAB / "runs/rts-vox-meta-paired-flanks-v1/nodes/node_0" / flanks.OUTPUT
ASSETS = {**flanks.ASSETS, "scorer": Path(__file__).resolve(), "flank_reader": flanks.ASSETS["scorer"],
          "flank_labels": SOURCE}
OUTPUT = "meta-paired-flanks-fit-index.json"


def examples(jobs):
    rows = []
    for job in jobs:
        for state in job["states"]:
            geometry = {int(key): v for key, v in state["geometry"].items()}
            vectors = flanks.inputs(state["context"], state["pairs"], geometry)
            truth = np.asarray([state["outcomes"][opp] for opp in flanks.OPPONENTS])
            assert truth.shape[1] == len(state["pairs"])
            delta = (truth - truth[:, :1]) / 2
            rows.append(dict(seed=job["seed"], mixed=job["mixed"], family=state["family"],
                             inputs=vectors, delta=delta))
    assert len(rows) == 40 * len(flanks.TRAIN)
    return rows


def evaluate(jobs, rows, models, split):
    labelled = []
    offset = 0
    for job in jobs:
        states = []
        for state in job["states"]:
            row = rows[offset]
            assert (row["seed"], row["mixed"], row["family"]) == (job["seed"], job["mixed"], state["family"])
            weights = models[f"{split}/{row[split]}"][1]
            learned = fit.cautious({i: x @ weights / flanks.absolute.VALUE_SCALE for i, x in row["inputs"].items()},
                                   fit.MARGIN)
            states.append(dict(state, learned=learned))
            offset += 1
        labelled.append(dict(job, states=states))
    assert offset == len(rows)
    return flanks.summarize(labelled, model=True)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen paired flank fitting inputs differ from the request")
    labels = json.loads(SOURCE.read_bytes())
    assert set(labels["seeds"]) == set(flanks.TRAIN) and set(flanks.TRAIN).isdisjoint(flanks.HOLDOUT)
    jobs = labels["jobs"]
    for job in jobs:
        for info in job["tables"].values():
            assert transfer.digest(SOURCE.parent / info["table"]) == info["sha256"]
    rows = examples(jobs)
    splits = {key: sorted({r[key] for r in rows}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(rows), **{f"{key}/{value}": [r[key] != value for r in rows]
             for key, groups in splits.items() for value in groups}}
    models, timing = fit.fit(rows, folds)
    reports = {key: evaluate(jobs, rows, models, key) for key in splits}
    result = dict(assets=frozen, modes=flanks.MODES, weights=models["full"][1], margin=fit.MARGIN,
                  reports=reports, timing=timing)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=reports["seed"]["comparison"]["pooled"]["learned-flanks"]["delta_points"],
                          points={name: report["groups"]["opponent"] for name, report in reports.items()}, timing=timing)),
          flush=True)


if __name__ == "__main__":
    main()
