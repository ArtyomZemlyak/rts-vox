"""Evaluate frozen RTS paired-flank controls on excluded map generations."""

import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
training = import_module("score-meta-paired-flanks-fit-v1")
flanks, transfer = training.flanks, training.transfer
MODEL = flanks.LAB / "runs/rts-vox-meta-paired-flanks-fit-v1/nodes/node_0" / training.OUTPUT
ASSETS = {**training.ASSETS, "scorer": Path(__file__).resolve(), "fit_reader": training.ASSETS["scorer"],
          "frozen_flank_model": MODEL}
OUTPUT = "meta-paired-flanks-transfer-index.json"


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen paired-flank transfer inputs differ from the request")
    model = json.loads(MODEL.read_bytes())
    assert model["margin"] == flanks.fit.MARGIN and model["assets"]["flank_labels"] == frozen["flank_labels"]
    assert set(flanks.TRAIN).isdisjoint(flanks.HOLDOUT)
    weights = np.asarray(model["weights"])
    controls = flanks.create_controls()
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: flanks.collect(job, controls, weights), flanks.source_jobs(flanks.HOLDOUT)))
    assert sum(len(job["states"]) for job in jobs) == 40 * len(flanks.HOLDOUT)
    summary = flanks.summarize(jobs, model=True)
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, seeds=flanks.HOLDOUT, modes=flanks.MODES,
                                           jobs=jobs, summary=summary), indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=summary["comparison"]["pooled"]["learned-flanks"]["delta_points"],
                          points=summary["groups"]["opponent"], actions=summary["paired_action_counts"])), flush=True)


if __name__ == "__main__":
    main()
